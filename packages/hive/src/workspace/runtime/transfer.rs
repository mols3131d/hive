//! Local write authority. The protocol owns the opaque journal and remote
//! decisions. Each change compares the complete journal under the UUID lock.
//! No guard or callback into the transport escapes this module.
use super::*;
use crate::config_file::MAX_FILE_BYTES;
use crate::config_git::{is_full_lowercase_oid, with_handoff_asset_bundle};
use crate::dolt::{
    PROJECT_SLUG_SCHEMA_VERSION, conversation_archive, is_commit_hash,
    offline_maintenance::verify_db, validate_restored_records,
};
use crate::workspace::init::{Installed, fd_path, reserve_state};
use crate::workspace::state::{Registration, check_identity, lookup_state};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;

const NAME: &str = "active-root.json";
const STAGED: &str = ".active-root.next";

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pins {
    pub(crate) workspace_id: String,
    pub(crate) policy_revision: String,
    pub(crate) dolt_commit: String,
    pub(crate) asset_git_commit: String,
    pub(crate) projects: Vec<Value>,
    pub(crate) conversations_sha256: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Copy {
    root: String,
    inode: u64,
    pins: Pins,
}

#[derive(Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Access {
    Reserved,
    Active(Copy),
    Frozen(Copy),
    Incoming(Copy),
}

impl Access {
    fn copy(&self) -> Option<&Copy> {
        match self {
            Self::Reserved => None,
            Self::Active(copy) | Self::Frozen(copy) | Self::Incoming(copy) => Some(copy),
        }
    }
}

#[derive(Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Enrolled {
    version: u8,
    workspace_id: String,
    access: Access,
    journal: String,
    checksum: String,
}

impl Enrolled {
    fn checksum(id: &str, access: &Access, journal: &str) -> Result<String, HiveError> {
        let bytes = serde_json::to_vec(&(id, access, journal)).map_err(|_| refused())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    fn new(id: &str, access: Access, journal: &str) -> Result<Self, HiveError> {
        let checksum = Self::checksum(id, &access, journal)?;
        let record = Self {
            version: 3,
            workspace_id: id.to_owned(),
            access,
            journal: journal.to_owned(),
            checksum,
        };
        record.validate(id)?;
        Ok(record)
    }

    fn validate(&self, id: &str) -> Result<(), HiveError> {
        if self.version != 3
            || !is_uuid(id)
            || self.workspace_id != id
            || self.access.copy().is_some_and(|copy| {
                copy.pins.workspace_id != id
                    || !Path::new(&copy.root).is_absolute()
                    || !is_commit_hash(&copy.pins.dolt_commit)
                    || !is_full_lowercase_oid(&copy.pins.asset_git_commit)
            })
            || !serde_json::from_str::<Value>(&self.journal).is_ok_and(|v| v.is_object())
            || Self::checksum(id, &self.access, &self.journal)? != self.checksum
        {
            return Err(refused());
        }
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>, HiveError> {
        let bytes = serde_json::to_vec(self).map_err(|_| refused())?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The transfer registration exceeds 64 KiB.",
            ));
        }
        Ok(bytes)
    }
}

// Never project a blocked registration into a v2 record on disk. Older
// binaries deny unknown fields as well as unsupported versions.
#[derive(Deserialize, Eq, PartialEq)]
#[serde(untagged)]
enum Record {
    Legacy(Registration),
    Paired(Box<Enrolled>),
}

impl Record {
    fn load(state: Option<&ScopedDirectory>, id: &str) -> Result<Option<Self>, HiveError> {
        let record = read_json(state, NAME)?;
        if let Some(Self::Paired(entry)) = &record {
            require_private_file(&regular(state.ok_or_else(refused)?, NAME)?)?;
            entry.validate(id)?;
        }
        Ok(record)
    }

    fn active(&self, workspace: &Candidate) -> Result<Option<&Copy>, HiveError> {
        match self {
            Self::Legacy(record) => {
                check_identity(
                    record.version,
                    &record.workspace_id,
                    &record.workspace_root,
                    workspace.workspace_id(),
                    json_path(&workspace.root.path)?,
                )?;
                Ok(None)
            }
            Self::Paired(entry) => match &entry.access {
                Access::Active(copy) if copy.matches(workspace)? => Ok(Some(copy)),
                _ => Err(refused()),
            },
        }
    }
}

pub(crate) fn registered_root(
    state: &ScopedDirectory,
    id: &str,
    path: &str,
) -> Result<bool, HiveError> {
    Ok(match Record::load(Some(state), id)? {
        Some(Record::Legacy(record)) => record.workspace_root == path,
        Some(Record::Paired(record)) => record.access.copy().is_some_and(|copy| copy.root == path),
        None => false,
    })
}

pub(crate) fn has_active(
    state: Option<&ScopedDirectory>,
    workspace: &Candidate,
) -> Result<bool, HiveError> {
    let Some(record) = Record::load(state, workspace.workspace_id())? else {
        return Ok(false);
    };
    record.active(workspace)?;
    Ok(true)
}

pub(super) fn require_active(
    state: &ScopedDirectory,
    workspace: &Candidate,
) -> Result<(), HiveError> {
    if !has_active(Some(state), workspace)? {
        return Err(unverified(
            "No active-root registration exists for this workspace.",
        ));
    }
    Ok(())
}

struct Locked {
    state: ScopedDirectory,
    held: File,
    record: Record,
}

impl Locked {
    fn observe(id: &str) -> Result<Self, HiveError> {
        let state = lookup_state(id, None)?.ok_or_else(refused)?;
        require_private_dir(&state)?;
        require_local_filesystem(&state)?;
        let held = lock_file(regular(&state, "lock")?, libc::LOCK_EX)?;
        require_private_file(&regular(&state, NAME)?)?;
        let record = Record::load(Some(&state), id)?.ok_or_else(refused)?;
        let locked = Self {
            state,
            held,
            record,
        };
        locked.check(id)?;
        Ok(locked)
    }

    fn open(id: &str) -> Result<Self, HiveError> {
        let locked = Self::observe(id)?;
        // A killed update can only leave uncommitted bytes at this private
        // name. Never interpret them as intent or as authority.
        if let Some(staged) = locked.state.open_regular(OsStr::new(STAGED))? {
            require_private_file(&staged)?;
            fs::remove_file(at(&locked.state, STAGED)).map_err(io_error)?;
        }
        // Complete an interrupted directory sync before exposing a journal
        // that could allow a remote request.
        sync(&locked.state)?;
        Ok(locked)
    }

    fn check(&self, id: &str) -> Result<(), HiveError> {
        crate::local_path::check_layout()?;
        require_current_directory(&self.state)?;
        if !same_file(&self.held, &regular(&self.state, "lock")?)?
            || Record::load(Some(&self.state), id)?.as_ref() != Some(&self.record)
        {
            return Err(refused());
        }
        Ok(())
    }

    fn expect(&self, expected: &str) -> Result<&Access, HiveError> {
        match &self.record {
            Record::Paired(entry) if entry.journal == expected => Ok(&entry.access),
            _ => Err(refused()),
        }
    }

    fn replace(&mut self, id: &str, access: Access, journal: &str) -> Result<(), HiveError> {
        let entry = Enrolled::new(id, access, journal)?;
        let bytes = entry.bytes()?;
        self.check(id)?;
        write_new(&self.state, STAGED, &bytes)?;
        self.check(id)?;
        fs::rename(at(&self.state, STAGED), at(&self.state, NAME)).map_err(io_error)?;
        sync(&self.state).map_err(|_| {
            HiveError::new(
                ErrorCode::UnknownWriteOutcome,
                "Could not confirm transfer registration durability. Check sync status.",
            )
        })?;
        self.record = Record::Paired(Box::new(entry));
        self.check(id)
    }
}

fn refused() -> HiveError {
    unverified(
        "Workspace transfer authority, journal or local history does not match. Check sync status.",
    )
}

impl Copy {
    fn matches(&self, workspace: &Candidate) -> Result<bool, HiveError> {
        Ok(self.root == json_path(&workspace.root.path)?
            && self.inode == workspace.root.file_identity()?.1
            && self.pins.workspace_id == workspace.workspace_id()
            && self.pins.policy_revision == workspace.policy_revision())
    }

    fn recheck(&self, locked: &Locked) -> Result<(), HiveError> {
        let workspace = read_explicit(Path::new(&self.root))?;
        if !self.matches(&workspace)?
            || inspect(
                locked,
                &workspace,
                self.pins.conversations_sha256.is_some(),
                None,
            )? != *self
        {
            return Err(refused());
        }
        Ok(())
    }
}

fn stopped(
    locked: &Locked,
    workspace: &Candidate,
    store: &recovery::Store,
) -> Result<(), HiveError> {
    locked.check(workspace.workspace_id())?;
    if locked.state.path.starts_with(&workspace.root.path)
        || workspace.root.path.starts_with(&locked.state.path)
    {
        return Err(refused());
    }
    check_stopped_store(workspace, &locked.state, store, false)?;
    let selected = read_explicit(&workspace.root.path)?;
    if !workspace.root.same_directory(&selected.root)?
        || workspace.workspace_id() != selected.workspace_id()
        || workspace.policy_revision() != selected.policy_revision()
        || workspace.storage_schema_version() != selected.storage_schema_version()
    {
        return Err(refused());
    }
    Ok(())
}

// Verify both parent graphs against the previous committed pair. Git's
// isolated, fully checked bundle cannot inherit a local replace ref.
fn continuity(
    installed: &Installed<'_>,
    db: &Path,
    assets: &Path,
    previous: &Pins,
    current: &Pins,
) -> Result<(), HiveError> {
    if previous.workspace_id != current.workspace_id
        || previous.policy_revision != current.policy_revision
        || installed.query(
            db,
            &format!(
                "SELECT DOLT_MERGE_BASE('{}', '{}') AS ancestor",
                previous.dolt_commit, current.dolt_commit
            ),
        )? != [json!({"ancestor": previous.dolt_commit})]
    {
        return Err(refused());
    }
    installed
        .git(
            assets,
            &[
                "merge-base",
                "--is-ancestor",
                &previous.asset_git_commit,
                &current.asset_git_commit,
            ],
        )
        .map_err(|_| refused())?;
    Ok(())
}

fn digest(value: &Value) -> Result<String, HiveError> {
    let bytes = serde_json::to_vec(value).map_err(|_| refused())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn inspect(
    locked: &Locked,
    workspace: &Candidate,
    include: bool,
    previous: Option<&Copy>,
) -> Result<Copy, HiveError> {
    let id = workspace.workspace_id();
    let store = recovery::Store::open(&workspace.root)?;
    stopped(locked, workspace, &store)?;
    crate::workspace::backup::verify_native_layout(
        &locked.state,
        &store.db,
        &store.dolt,
        &store.noms,
    )?;
    let scratch = tempfile::Builder::new()
        .prefix("hive-transfer-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .map_err(io_error)?;
    let scratch_dir = ScopedDirectory::open_absolute(scratch.path())?;
    let installed = Installed::check(scratch_dir.directory_file())?;
    let db = fd_path(store.db.directory_file());
    let schema = workspace.storage_schema_version();
    let revision = verify_db(&installed, &db, id, schema)?;
    let receipts =
        crate::dolt::offline_maintenance::verify_transfer_history(&installed, &db, &revision)?;
    if receipts != 0 {
        recovery::inspect_transfer(
            &scratch_dir,
            &store,
            workspace,
            installed.dolt_binary(),
            |snapshot| crate::dolt::writes::verify_transfer_receipts(snapshot, &revision, receipts),
        )
        .map_err(|_| {
            unverified("Could not verify receipt evidence and committed effects on a private copy.")
        })?;
    }
    let slug = if schema == PROJECT_SLUG_SCHEMA_VERSION {
        "slug"
    } else {
        "NULL"
    };
    let projects = installed
        .query(
            &db,
            &format!("SELECT id, {slug} AS slug FROM projects AS OF '{revision}' ORDER BY id"),
        )?
        .into_iter()
        .map(|row| json!({"id":row["id"], "slug":row["slug"]}))
        .collect();
    with_handoff_asset_bundle(
        &workspace.root,
        scratch.path(),
        &scratch.path().join("assets.bundle"),
        |asset, assets, recheck_assets| {
            let queens =
                validate_restored_records(&installed, &db, &revision, id, schema, |path| {
                    installed.read_committed_soul(assets, asset, path)
                })?;
            let conversations_sha256 = if include {
                let section = conversation_archive::inspect(&workspace.root, None, id, &queens)?;
                Some(digest(
                    &serde_json::to_value(section).map_err(|_| refused())?,
                )?)
            } else {
                None
            };
            let pins = Pins {
                workspace_id: id.to_owned(),
                policy_revision: workspace.policy_revision().to_owned(),
                dolt_commit: revision,
                asset_git_commit: asset.to_owned(),
                projects,
                conversations_sha256,
            };
            if let Some(previous) = previous {
                continuity(&installed, &db, assets, &previous.pins, &pins)?;
            }
            recheck_assets()?;
            stopped(locked, workspace, &store)?;
            Ok(Copy {
                root: json_path(&workspace.root.path)?.to_owned(),
                inode: workspace.root.file_identity()?.1,
                pins,
            })
        },
    )
}

pub(crate) fn read(id: &str) -> Result<Option<String>, HiveError> {
    if lookup_state(id, None)?.is_none() {
        return Ok(None);
    }
    Ok(match Locked::open(id)?.record {
        Record::Legacy(_) => None,
        Record::Paired(entry) => Some(entry.journal),
    })
}

pub(crate) fn reserve(id: &str, next: &str) -> Result<(), HiveError> {
    reserve_state(id, &Enrolled::new(id, Access::Reserved, next)?.bytes()?)
}

pub(crate) fn enroll(id: &str, root: &Path, next: &str) -> Result<(), HiveError> {
    let mut locked = Locked::open(id)?;
    let workspace = read_explicit(root)?;
    if workspace.workspace_id() != id || locked.record.active(&workspace)?.is_some() {
        return Err(refused());
    }
    let source = inspect(&locked, &workspace, false, None)?;
    locked.replace(id, Access::Active(source), next)
}

pub(crate) fn preview(root: &Path, include: bool) -> Result<Pins, HiveError> {
    let workspace = read_explicit(root)?;
    let locked = Locked::open(workspace.workspace_id())?;
    let previous = locked.record.active(&workspace)?.ok_or_else(refused)?;
    Ok(inspect(&locked, &workspace, include, Some(previous))?.pins)
}

pub(crate) fn freeze(
    root: &Path,
    expected: &str,
    next: &str,
    destination: &Path,
    include: bool,
    expected_pins: &Pins,
) -> Result<Value, HiveError> {
    let workspace = read_explicit(root)?;
    let id = workspace.workspace_id();
    let mut locked = Locked::open(id)?;
    match locked.expect(expected)? {
        Access::Active(previous) if expected != next && previous.matches(&workspace)? => {
            let source = inspect(&locked, &workspace, include, Some(previous))?;
            if source.pins != *expected_pins {
                return Err(refused());
            }
            locked.replace(id, Access::Frozen(source), next)?;
        }
        Access::Frozen(source)
            if expected == next && source.matches(&workspace)? && source.pins == *expected_pins =>
        {
            source.recheck(&locked)?;
        }
        _ => return Err(refused()),
    }
    // From here even a failed backup leaves the same recoverable frozen intent.
    let store = recovery::Store::open(&workspace.root)?;
    let result = crate::workspace::backup::create(
        &workspace,
        &locked.state,
        &store.db,
        &store.dolt,
        &store.noms,
        (destination, include),
        || stopped(&locked, &workspace, &store),
    )?;
    let manifest = &result["manifest"];
    if manifest["workspace_id"] != expected_pins.workspace_id
        || manifest["policy_revision"] != expected_pins.policy_revision
        || manifest["dolt_commit"] != expected_pins.dolt_commit
        || manifest["asset_git_commit"] != expected_pins.asset_git_commit
        || manifest.get("conversations").map(digest).transpose()?
            != expected_pins.conversations_sha256
    {
        return Err(refused());
    }
    Ok(result)
}

pub(crate) fn advance(id: &str, expected: &str, next: &str) -> Result<(), HiveError> {
    let mut locked = Locked::open(id)?;
    let access = locked.expect(expected)?;
    match access {
        Access::Active(_) => return Err(refused()),
        Access::Frozen(copy) | Access::Incoming(copy) => copy.recheck(&locked)?,
        Access::Reserved => (),
    }
    locked.replace(id, access.clone(), next)
}

fn receive(
    locked: &Locked,
    workspace: &Candidate,
    include: bool,
    access: &Access,
) -> Result<Copy, HiveError> {
    let previous = match access {
        Access::Active(_) => return Err(refused()),
        Access::Reserved => None,
        Access::Frozen(old) | Access::Incoming(old) => {
            if old.root == json_path(&workspace.root.path)? {
                return Err(refused());
            }
            old.recheck(locked)?;
            Some(old)
        }
    };
    inspect(locked, workspace, include, previous)
}

pub(crate) fn restored(root: &Path, include: bool) -> Result<Pins, HiveError> {
    let workspace = read_explicit(root)?;
    let locked = Locked::open(workspace.workspace_id())?;
    let Record::Paired(entry) = &locked.record else {
        return Err(refused());
    };
    Ok(receive(&locked, &workspace, include, &entry.access)?.pins)
}

pub(crate) fn incoming(
    root: &Path,
    expected: Option<&str>,
    next: &str,
    pins: &Pins,
) -> Result<(), HiveError> {
    let workspace = read_explicit(root)?;
    let id = workspace.workspace_id();
    let mut locked = Locked::open(id)?;
    let access = locked.expect(expected.ok_or_else(refused)?)?;
    let copy = receive(
        &locked,
        &workspace,
        pins.conversations_sha256.is_some(),
        access,
    )?;
    if copy.pins != *pins {
        return Err(refused());
    }
    locked.replace(id, Access::Incoming(copy), next)
}

/// Recover the received preview without granting authority or inspecting a
/// potentially changed target. Both acceptance and activation revalidate it.
pub(crate) fn incoming_pins(id: &str, expected: &str) -> Result<Pins, HiveError> {
    match Locked::observe(id)?.expect(expected)? {
        Access::Incoming(copy) => Ok(copy.pins.clone()),
        _ => Err(refused()),
    }
}

pub(crate) fn reopen(root: &Path, expected: &str, next: &str) -> Result<(), HiveError> {
    grant(root, expected, next, false)
}

pub(crate) fn activate(root: &Path, expected: &str, next: &str) -> Result<(), HiveError> {
    grant(root, expected, next, true)
}

fn grant(root: &Path, expected: &str, next: &str, incoming: bool) -> Result<(), HiveError> {
    let workspace = read_explicit(root)?;
    let id = workspace.workspace_id();
    let mut locked = Locked::open(id)?;
    let copy = match (incoming, locked.expect(expected)?) {
        (true, Access::Incoming(copy)) | (false, Access::Frozen(copy)) => copy,
        _ => return Err(refused()),
    };
    if !copy.matches(&workspace)? || expected == next {
        return Err(refused());
    }
    copy.recheck(&locked)?;
    locked.replace(id, Access::Active(copy.clone()), next)
}

#[cfg(test)]
mod tests;
