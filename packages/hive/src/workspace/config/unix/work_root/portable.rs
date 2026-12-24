use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::storage::{
    ensure_directory, legacy_settings, publish_checked, publish_file, reopen_work_root,
};
use super::{io_error, validate_scope_ids};
use crate::cli::is_slug;
use crate::config_file::{ScopedDirectory, parse_strict_yaml, untagged};
use crate::dolt::{is_uuid, is_uuid_v7};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{json_path, namespace, xdg_base};
use crate::workspace::config::unix::{invalid, require_version};
use crate::workspace::config::{Candidate, read_explicit, validate_path};

const BINDINGS: &str = "scope-bindings.yml";
const ATTACHMENTS: &str = "work-roots";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Portable {
    #[serde(deserialize_with = "untagged")]
    version: Value,
    #[serde(deserialize_with = "untagged")]
    pub(super) workspace_id: String,
    #[serde(deserialize_with = "untagged")]
    pub(super) area_id: String,
    #[serde(deserialize_with = "untagged")]
    pub(super) project_id: String,
}

impl Portable {
    pub(super) fn new(workspace_id: String, area_id: String, project_id: String) -> Self {
        Self {
            version: json!(1),
            workspace_id,
            area_id,
            project_id,
        }
    }

    pub(super) fn parse(bytes: &[u8]) -> Result<Self, HiveError> {
        let value: Self = parse_strict_yaml(bytes, "Portable work scope")?;
        value.validate()?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), HiveError> {
        require_version(&self.version, 1, "Portable work scope version")?;
        if !is_uuid(&self.workspace_id) {
            return Err(invalid(
                "Portable work scope requires an exact workspace UUID.",
            ));
        }
        validate_scope_ids(
            Some(&self.area_id),
            Some(&self.project_id),
            ErrorCode::InvalidConfig,
            "portable",
        )
    }

    pub(super) fn read(path: &Path) -> Result<Self, HiveError> {
        let (parent, name) = file_parts(path)?;
        let bytes = ScopedDirectory::open_absolute(parent)?
            .read(name)?
            .ok_or_else(|| {
                HiveError::new(
                    ErrorCode::NotFound,
                    "The portable work scope file is missing.",
                )
            })?;
        Self::parse(&bytes)
    }

    pub(super) fn export(&self, path: &Path) -> Result<(), HiveError> {
        let (parent, name) = file_parts(path)?;
        // JSON is a YAML subset; only the version and canonical IDs are emitted.
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|_| invalid("Could not encode the portable scope."))?;
        publish_file(&ScopedDirectory::open_absolute(parent)?, name, &bytes)
    }
}

fn file_parts(path: &Path) -> Result<(&Path, &OsStr), HiveError> {
    validate_path(path)?;
    path.parent()
        .zip(path.file_name())
        .ok_or_else(|| invalid("Select a file path for the portable work scope."))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bindings {
    #[serde(deserialize_with = "untagged")]
    version: Value,
    workspaces: Vec<Binding>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub(super) alias: String,
    pub(super) workspace_id: String,
    pub(super) root: String,
    #[serde(default)]
    projects: HashMap<String, String>,
}

impl Binding {
    pub(super) fn verify(&self, candidate: &Candidate) -> Result<(), HiveError> {
        if candidate.root.path.as_os_str() != OsStr::new(&self.root)
            || candidate.workspace_id() != self.workspace_id
        {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                format!("The local scope binding does not match the canonical data root and descriptor UUID. Check {}/scope-bindings.yml and workspace status.", namespace()),
            ).with_input("workspace", "scope-binding"));
        }
        Ok(())
    }

    pub(super) fn candidate(&self) -> Result<Candidate, HiveError> {
        let candidate = read_explicit(Path::new(&self.root)).map_err(|mut error| {
            error.add_hint(&format!(
                "Check the bound data root in {}/scope-bindings.yml.",
                namespace()
            ));
            error.with_input("workspace", "scope-binding")
        })?;
        self.verify(&candidate)?;
        Ok(candidate)
    }

    pub(super) fn legacy_project_id(&self, selector: &str) -> Option<&str> {
        self.projects.get(selector).map(String::as_str)
    }

    pub(super) fn project_alias(&self, id: &str) -> Option<&str> {
        self.projects
            .iter()
            .find_map(|(alias, uuid)| (uuid == id).then_some(alias.as_str()))
    }
}

pub(super) struct Store(PathBuf);

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RootIdentity {
    device: u64,
    inode: u64,
    birth: Option<(u64, u32)>,
}

impl RootIdentity {
    fn read(root: &ScopedDirectory) -> Result<Self, HiveError> {
        let meta = root.directory_file().metadata().map_err(io_error)?;
        let birth = meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|time| (time.as_secs(), time.subsec_nanos()));
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
            birth,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    work_root_identity: RootIdentity,
    selection: Portable,
}

impl Store {
    pub(super) fn discover(home: Option<&Path>) -> Option<Self> {
        xdg_base("XDG_CONFIG_HOME", home, ".config").map(|base| Self(base.join(namespace())))
    }

    pub(super) fn required(home: Option<&Path>) -> Result<Self, HiveError> {
        Self::discover(home).ok_or_else(|| {
            invalid("Set an absolute XDG_CONFIG_HOME or HOME for portable work scopes.")
        })
    }

    pub(super) fn has_bindings(&self) -> Result<bool, HiveError> {
        Self::exists(&self.0.join(BINDINGS))
    }

    pub(super) fn binding(&self, key: &str, by_uuid: bool) -> Result<Binding, HiveError> {
        if !by_uuid && !valid_alias(key) {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "Use a lowercase kebab-case workspace alias.",
            )
            .with_input("workspace", "cli"));
        }
        let bytes = self.read(&self.0, OsStr::new(BINDINGS))?.ok_or_else(|| {
            invalid(format!(
                "Local scope bindings are missing. Define the workspace in {}/scope-bindings.yml.",
                namespace()
            ))
        })?;
        let bindings: Bindings = parse_strict_yaml(&bytes, "Local scope bindings")?;
        require_version(&bindings.version, 1, "Local scope bindings version")?;
        let mut aliases = HashSet::new();
        let mut uuids = HashSet::new();
        let mut roots = HashSet::new();
        for binding in &bindings.workspaces {
            let root = Path::new(&binding.root);
            validate_path(root)?;
            if !root.is_absolute()
                || root.components().any(|part| part == Component::ParentDir)
                || root.components().collect::<PathBuf>().as_os_str() != root.as_os_str()
                || !valid_alias(&binding.alias)
                || !is_uuid(&binding.workspace_id)
            {
                return Err(invalid(
                    "Each scope binding requires a canonical absolute root, workspace UUID and lowercase kebab-case alias.",
                ));
            }
            if !aliases.insert(&binding.alias)
                || !uuids.insert(&binding.workspace_id)
                || !roots.insert(root)
            {
                return Err(invalid(format!(
                    "Duplicate workspace alias, UUID or root in {}/scope-bindings.yml. Use a single binding per workspace.",
                    namespace()
                )));
            }
            let mut projects = HashSet::new();
            if binding.projects.iter().any(|(alias, uuid)| {
                !valid_alias(alias) || !is_uuid_v7(uuid) || !projects.insert(uuid)
            }) {
                return Err(invalid(
                    "Project aliases must be lowercase kebab-case and map one-to-one to UUIDv7 IDs within each workspace.",
                ));
            }
        }
        bindings.workspaces.into_iter().find(|binding| {
            key == if by_uuid { &binding.workspace_id } else { &binding.alias }
        }).ok_or_else(|| HiveError::new(
            ErrorCode::NotFound,
            format!("No local scope binding matches the selected workspace. Check the aliases and canonical UUIDs in {}/scope-bindings.yml.", namespace()),
        ).with_input("workspace", "scope-binding"))
    }

    pub(super) fn attachment_path(&self, root: &Path) -> Result<PathBuf, HiveError> {
        let digest = Sha256::digest(json_path(root)?.as_bytes());
        Ok(self.0.join(ATTACHMENTS).join(format!("{digest:x}.yml")))
    }

    pub(super) fn has_attachment(&self, root: &Path) -> Result<bool, HiveError> {
        Self::exists(&self.attachment_path(root)?)
    }

    pub(super) fn attachment(&self, root: &ScopedDirectory) -> Result<Option<Portable>, HiveError> {
        let path = self.attachment_path(&root.path)?;
        let (parent, name) = file_parts(&path)?;
        let Some(bytes) = self.read(parent, name)? else {
            return Ok(None);
        };
        let attachment: Attachment = parse_strict_yaml(&bytes, "Local work-root attachment")?;
        reopen_work_root(root)?;
        if attachment.work_root_identity != RootIdentity::read(root)? {
            return Err(HiveError::new(
                ErrorCode::ConcurrentChange,
                format!(
                    "The saved attachment belongs to a different directory identity. Move the stale local file aside before setting up this work root: {}.",
                    path.display()
                ),
            ));
        }
        attachment.selection.validate()?;
        Ok(Some(attachment.selection))
    }

    pub(super) fn attach(
        &self,
        root: &ScopedDirectory,
        selection: &Portable,
    ) -> Result<(), HiveError> {
        self.attach_checked(root, selection, || {})
    }

    fn attach_checked(
        &self,
        root: &ScopedDirectory,
        selection: &Portable,
        observe_boundary: impl Fn(),
    ) -> Result<(), HiveError> {
        let dir = ScopedDirectory::open_absolute(&self.0)?;
        let attachments = ensure_directory(&dir, OsStr::new(ATTACHMENTS))?;
        let path = self.attachment_path(&root.path)?;
        let (_, name) = file_parts(&path)?;
        let bytes = serde_json::to_vec_pretty(&json!({
            "work_root_identity": RootIdentity::read(root)?,
            "selection": selection,
        }))
        .map_err(|_| invalid("Could not encode the local work-root attachment."))?;
        dir.directory_file().sync_all().map_err(io_error)?;
        publish_checked(&attachments, name, &bytes, || {
            observe_boundary();
            let current = reopen_work_root(root)?;
            if legacy_settings(&current)?.is_some() {
                return Err(HiveError::new(
                    ErrorCode::AlreadyExists,
                    "A legacy selection exists at this work root.",
                ));
            }
            Ok(())
        })
    }

    fn read(&self, parent: &Path, name: &OsStr) -> Result<Option<Vec<u8>>, HiveError> {
        if Self::exists(&parent.join(name))? {
            ScopedDirectory::open_absolute(parent)?.read(name)
        } else {
            Ok(None)
        }
    }

    fn exists(path: &Path) -> Result<bool, HiveError> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(HiveError::new(
                ErrorCode::IoError,
                "Could not inspect the local portable scope store.",
            )),
        }
    }
}

fn valid_alias(value: &str) -> bool {
    value.len() <= 100 && is_slug(value) && !is_uuid(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::config::unix::work_root::WorkRoot;
    use std::{cell::Cell, fs};

    fn synthetic_scope() -> Portable {
        Portable::new(
            "01900000-0000-4000-8000-000000000001".into(),
            "01900000-0000-7000-8000-000000000002".into(),
            "01900000-0000-7000-8000-000000000003".into(),
        )
    }

    #[test]
    fn replacement_before_publication_leaves_no_file_and_later_replacement_leaves_stale_file() {
        for replace_at in [1, 2] {
            let fixture = tempfile::tempdir().unwrap();
            let path = fixture.path().join("work");
            let moved = fixture.path().join("moved");
            let store = Store(fixture.path().join("config"));
            fs::create_dir(&path).unwrap();
            fs::create_dir(&store.0).unwrap();
            let root = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
            let check = Cell::new(0);
            let result = root.publish_unconfigured(Some(&store), |locked| {
                store.attach_checked(locked, &synthetic_scope(), || {
                    check.set(check.get() + 1);
                    if check.get() == replace_at {
                        fs::rename(&path, &moved).unwrap();
                        fs::create_dir(&path).unwrap();
                        let replacement = ScopedDirectory::open_absolute(&path).unwrap();
                        if replace_at == 2 {
                            assert!(matches!(store.attachment(&replacement), Err(error)
                                if matches!(error.code, ErrorCode::ConcurrentChange)));
                        }
                    }
                })
            });
            let error = result.unwrap_err();
            assert!(matches!(error.code, ErrorCode::ConcurrentChange));
            assert_eq!(check.get(), replace_at);
            if replace_at == 2 {
                assert!(error.to_string().contains("Publication already occurred"));
                assert!(
                    matches!(WorkRoot::open(&path, "cli", Some(&store)), Err(error)
                    if matches!(error.code, ErrorCode::ConcurrentChange))
                );
                fs::rename(
                    store.attachment_path(&path).unwrap(),
                    fixture.path().join("stale.yml"),
                )
                .unwrap();
            } else {
                assert!(!error.to_string().contains("Publication already occurred"));
            }
            assert_eq!(fs::read_dir(store.0.join(ATTACHMENTS)).unwrap().count(), 0);
            let replacement = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
            assert!(replacement.attachment.is_none());
            replacement
                .publish_unconfigured(Some(&store), |locked| {
                    store.attach(locked, &synthetic_scope())
                })
                .unwrap();
            assert!(
                WorkRoot::open(&path, "cli", Some(&store))
                    .unwrap()
                    .attachment
                    .is_some()
            );
        }
    }

    #[test]
    fn earlier_setup_failure_preserves_the_replacement_attachment() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("work");
        let store = Store(fixture.path().join("config"));
        fs::create_dir(&path).unwrap();
        fs::create_dir(&store.0).unwrap();
        let root = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
        let checks = Cell::new(0);
        let mut replacement_scope = synthetic_scope();
        replacement_scope.project_id = "01900000-0000-7000-8000-000000000004".into();
        let result = root.publish_unconfigured(Some(&store), |locked| {
            store.attach_checked(locked, &synthetic_scope(), || {
                checks.set(checks.get() + 1);
                if checks.get() == 2 {
                    fs::rename(&path, fixture.path().join("moved")).unwrap();
                    fs::create_dir(&path).unwrap();
                    assert!(
                        matches!(WorkRoot::open(&path, "cli", Some(&store)), Err(error)
                        if matches!(error.code, ErrorCode::ConcurrentChange))
                    );
                    // Simulate management of the stale entry and publication by
                    // the newly locked directory before the old call returns.
                    fs::rename(
                        store.attachment_path(&path).unwrap(),
                        fixture.path().join("stale.yml"),
                    )
                    .unwrap();
                    let replacement = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
                    replacement
                        .publish_unconfigured(Some(&store), |locked| {
                            store.attach(locked, &replacement_scope)
                        })
                        .unwrap();
                }
            })
        });
        assert!(matches!(result, Err(error) if matches!(error.code, ErrorCode::ConcurrentChange)));
        let attachment = WorkRoot::open(&path, "cli", Some(&store))
            .unwrap()
            .attachment
            .unwrap();
        assert_eq!(attachment.project_id, replacement_scope.project_id);
    }

    #[test]
    fn lookup_refuses_replacement_and_legacy_still_takes_precedence() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("work");
        let moved = fixture.path().join("moved");
        let store = Store(fixture.path().join("config"));
        fs::create_dir(&path).unwrap();
        fs::create_dir(&store.0).unwrap();
        let root = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
        root.publish_unconfigured(Some(&store), |locked| {
            store.attach(locked, &synthetic_scope())
        })
        .unwrap();
        fs::rename(&path, &moved).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(
            WorkRoot::open(&moved, "cli", Some(&store))
                .unwrap()
                .attachment
                .is_none()
        );
        assert!(
            matches!(WorkRoot::open(&path, "cli", Some(&store)), Err(error)
            if matches!(error.code, ErrorCode::ConcurrentChange))
        );
        fs::create_dir_all(path.join(".local/hive")).unwrap();
        fs::write(path.join(super::super::FILE), "version: 1\n").unwrap();
        let legacy = WorkRoot::open(&path, "cli", Some(&store)).unwrap();
        assert!(legacy.settings.is_some());
        assert!(legacy.attachment.is_none());
        assert!(store.has_attachment(&path).unwrap());
    }

    #[test]
    fn portable_scope_accepts_only_the_version_and_canonical_ids() {
        let source = concat!(
            "version: 1\n",
            "workspace_id: 01900000-0000-4000-8000-000000000001\n",
            "area_id: 01900000-0000-7000-8000-000000000002\n",
            "project_id: 01900000-0000-7000-8000-000000000003\n",
        );
        let scope = Portable::parse(source.as_bytes()).unwrap();
        let serialized = serde_json::to_vec(&scope).unwrap();
        let loaded = Portable::parse(&serialized).unwrap();
        assert_eq!(loaded.workspace_id, scope.workspace_id);
        for invalid in [
            format!("{source}workspace_alias: unexpected\n"),
            format!("{source}root: /tmp/unexpected\n"),
            format!("{source}version: 1\n"),
            source.replace("version: 1", "version: '1'"),
            source.replace("7000", "4000"),
        ] {
            assert!(Portable::parse(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }
}
