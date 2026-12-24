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
use crate::workspace::init::{Installed, fd_path, reserve_state, same_directory};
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

#[derive(Clone, Copy)]
pub(crate) enum RequiredAccess {
    Active,
    Waiting,
    Frozen,
    Incoming,
}

impl RequiredAccess {
    fn matches(self, access: &Access) -> bool {
        matches!(
            (self, access),
            (Self::Active, Access::Active(_))
                | (
                    Self::Waiting,
                    Access::Reserved | Access::Frozen(_) | Access::Incoming(_)
                )
                | (Self::Frozen, Access::Frozen(_))
                | (Self::Incoming, Access::Incoming(_))
        )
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
        self.replace_checked(id, access, journal, || Ok(()))
    }

    fn replace_checked(
        &mut self,
        id: &str,
        access: Access,
        journal: &str,
        check_target: impl FnOnce() -> Result<(), HiveError>,
    ) -> Result<(), HiveError> {
        let entry = Enrolled::new(id, access, journal)?;
        let bytes = entry.bytes()?;
        self.check(id)?;
        write_new(&self.state, STAGED, &bytes)?;
        self.check(id)?;
        check_target()?;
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

// These are capacity probes for a new transfer only. The protocol supplies
// the opaque journal strings, while the runtime owns the v3 envelope.
pub(crate) struct OutgoingJournals {
    pub(crate) frozen: String,
    pub(crate) uploading: String,
    pub(crate) publishing: String,
    pub(crate) offered: String,
    pub(crate) reopened: String,
    pub(crate) cancelled: String,
    pub(crate) waiting: String,
}

pub(crate) struct IncomingJournals {
    pub(crate) received: String,
    pub(crate) accepting: String,
    pub(crate) activated: String,
    pub(crate) waiting: String,
}

impl Copy {
    fn check_size(&self, access: fn(Self) -> Access, journal: &str) -> Result<(), HiveError> {
        Enrolled::new(&self.pins.workspace_id, access(self.clone()), journal)?.bytes()?;
        Ok(())
    }

    fn check_outgoing(&self, journals: &OutgoingJournals) -> Result<(), HiveError> {
        self.check_size(Access::Frozen, &journals.frozen)?;
        self.check_size(Access::Frozen, &journals.uploading)?;
        self.check_size(Access::Frozen, &journals.publishing)?;
        self.check_size(Access::Frozen, &journals.offered)?;
        self.check_size(Access::Active, &journals.reopened)?;
        self.check_size(Access::Active, &journals.cancelled)?;
        self.check_size(Access::Frozen, &journals.waiting)
    }

    fn check_incoming(&self, journals: &IncomingJournals) -> Result<(), HiveError> {
        self.check_size(Access::Incoming, &journals.received)?;
        self.check_size(Access::Incoming, &journals.accepting)?;
        self.check_size(Access::Active, &journals.activated)?;
        self.check_size(Access::Incoming, &journals.waiting)
    }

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

fn projects(
    installed: &Installed<'_>,
    db: &Path,
    revision: &str,
    schema: u32,
) -> Result<Vec<Value>, HiveError> {
    let slug = if schema == PROJECT_SLUG_SCHEMA_VERSION {
        "slug"
    } else {
        "NULL"
    };
    Ok(installed
        .query(
            db,
            &format!("SELECT id, {slug} AS slug FROM projects AS OF '{revision}' ORDER BY id"),
        )?
        .into_iter()
        .map(|row| json!({"id":row["id"], "slug":row["slug"]}))
        .collect())
}

fn conversation_digest(section: &conversation_archive::Conversations) -> Result<String, HiveError> {
    digest(&serde_json::to_value(section).map_err(|_| refused())?)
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
    let projects = projects(&installed, &db, &revision, schema)?;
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
                Some(conversation_digest(&section)?)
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

// The first observation retains only values. No file or lock is held while
// the caller reads the control history.
#[derive(PartialEq, Eq)]
struct StateIdentity {
    path: PathBuf,
    directory: (u64, u64),
    lock: (u64, u64),
}

impl Locked {
    fn identity(&self) -> Result<StateIdentity, HiveError> {
        let lock = self.held.metadata().map_err(io_error)?;
        Ok(StateIdentity {
            path: self.state.path.clone(),
            directory: self.state.file_identity()?,
            lock: (lock.dev(), lock.ino()),
        })
    }
}

pub(crate) struct Observation {
    pub(crate) journal: String,
    checksum: String,
    state: StateIdentity,
}

pub(crate) fn read(id: &str) -> Result<Option<Observation>, HiveError> {
    if lookup_state(id, None)?.is_none() {
        return Ok(None);
    }
    let locked = Locked::open(id)?;
    let state = locked.identity()?;
    Ok(match locked.record {
        Record::Legacy(_) => None,
        Record::Paired(entry) => Some(Observation {
            journal: entry.journal,
            checksum: entry.checksum,
            state,
        }),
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

pub(crate) fn preview(
    root: &Path,
    include: bool,
    expected: &str,
    journals: &OutgoingJournals,
) -> Result<Pins, HiveError> {
    let workspace = read_explicit(root)?;
    let locked = Locked::open(workspace.workspace_id())?;
    locked.expect(expected)?;
    let previous = locked.record.active(&workspace)?.ok_or_else(refused)?;
    let source = inspect(&locked, &workspace, include, Some(previous))?;
    source.check_outgoing(journals)?;
    Ok(source.pins)
}

pub(crate) fn freeze(
    root: &Path,
    expected: &str,
    next: &str,
    destination: &Path,
    expected_pins: &Pins,
    journals: &OutgoingJournals,
) -> Result<Value, HiveError> {
    let include = expected_pins.conversations_sha256.is_some();
    let workspace = read_explicit(root)?;
    let id = workspace.workspace_id();
    let mut locked = Locked::open(id)?;
    match locked.expect(expected)? {
        Access::Active(previous) if expected != next && previous.matches(&workspace)? => {
            let source = inspect(&locked, &workspace, include, Some(previous))?;
            if source.pins != *expected_pins {
                return Err(refused());
            }
            source.check_outgoing(journals)?;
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

pub(crate) struct Receive {
    pub(crate) expected: String,
    pub(crate) access: RequiredAccess,
    pub(crate) journals: IncomingJournals,
}

impl Receive {
    fn require<'a>(&self, locked: &'a Locked) -> Result<&'a Access, HiveError> {
        let access = locked.expect(&self.expected)?;
        if !self.access.matches(access) || matches!(access, Access::Active(_)) {
            return Err(refused());
        }
        Ok(access)
    }
}

pub(in crate::workspace) fn staged_pins(
    installed: &Installed<'_>,
    db: &Path,
    manifest: &crate::workspace::backup::Manifest,
    conversations: Option<&conversation_archive::Conversations>,
) -> Result<Pins, HiveError> {
    Ok(Pins {
        workspace_id: manifest.workspace_id.clone(),
        policy_revision: manifest.policy_revision.clone(),
        dolt_commit: manifest.dolt_commit.clone(),
        asset_git_commit: manifest.asset_git_commit.clone(),
        projects: projects(
            installed,
            db,
            &manifest.dolt_commit,
            manifest.storage_schema_version,
        )?,
        conversations_sha256: conversations.map(conversation_digest).transpose()?,
    })
}

// Keep an independent, unlocked descriptor across the remote confirmation.
// A different directory with identical snapshot contents is not this restore.
pub(crate) struct RestoredTarget {
    directory: File,
    copy: Copy,
    receive: Receive,
}

pub(in crate::workspace) fn publish_inactive(
    receive: Receive,
    directory: File,
    root: &Path,
    pins: Pins,
    publish: impl FnOnce() -> Result<(), HiveError>,
) -> Result<RestoredTarget, HiveError> {
    let copy = Copy {
        root: json_path(root)?.to_owned(),
        inode: directory.metadata().map_err(io_error)?.ino(),
        pins,
    };
    copy.check_incoming(&receive.journals)?;
    let id = &copy.pins.workspace_id;
    let locked = Locked::open(id)?;
    receive.require(&locked)?;
    locked.check(id)?;
    publish()?;
    Ok(RestoredTarget {
        directory,
        copy,
        receive,
    })
}

impl RestoredTarget {
    fn verify(&self, locked: &Locked) -> Result<(), HiveError> {
        let access = self.receive.require(locked)?;
        let workspace = read_explicit(Path::new(&self.copy.root))?;
        if !self.copy.matches(&workspace)?
            || !same_directory(&self.directory, workspace.root.directory_file())?
            || receive(
                locked,
                &workspace,
                self.copy.pins.conversations_sha256.is_some(),
                access,
            )? != self.copy
        {
            return Err(refused());
        }
        self.check_directory()
    }

    fn check_directory(&self) -> Result<(), HiveError> {
        let current = ScopedDirectory::open_absolute(Path::new(&self.copy.root))?;
        if !same_directory(&self.directory, current.directory_file())? {
            return Err(refused());
        }
        Ok(())
    }
}

pub(crate) fn restored(target: &RestoredTarget) -> Result<&Pins, HiveError> {
    let locked = Locked::open(&target.copy.pins.workspace_id)?;
    target.verify(&locked)?;
    Ok(&target.copy.pins)
}

pub(crate) fn incoming(target: &RestoredTarget, next: &str) -> Result<(), HiveError> {
    let id = &target.copy.pins.workspace_id;
    let mut locked = Locked::open(id)?;
    target.verify(&locked)?;
    locked.replace_checked(id, Access::Incoming(target.copy.clone()), next, || {
        target.check_directory()
    })
}

/// Confirm the local half of remote status and return only registered pins.
/// Do not inspect the restore or clean interrupted updates during this read.
pub(crate) fn observe_status(
    id: &str,
    prior: &Observation,
    required: RequiredAccess,
) -> Result<Option<Pins>, HiveError> {
    let locked = Locked::observe(id)?;
    let Record::Paired(entry) = &locked.record else {
        return Err(refused());
    };
    if locked.identity()? != prior.state {
        return Err(refused());
    }
    if entry.journal != prior.journal || entry.checksum != prior.checksum {
        return Err(HiveError::new(
            ErrorCode::ConcurrentChange,
            "The local transfer changed during the remote check. Check sync status again.",
        ));
    }
    if !required.matches(&entry.access) {
        return Err(refused());
    }
    match (required, &entry.access) {
        (RequiredAccess::Incoming, Access::Incoming(copy)) => Ok(Some(copy.pins.clone())),
        _ => Ok(None),
    }
}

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
pub(crate) use tests::registration_fixture;
#[cfg(test)]
mod tests;
