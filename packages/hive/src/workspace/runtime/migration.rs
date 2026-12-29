//! Explicit, one-step offline upgrades of a registered workspace.

use super::*;
use crate::dolt::{
    LEDGER_LIMIT, PROJECT_SLUG_MIGRATION, PROJECT_SLUG_SCHEMA_VERSION, TASK_ARTIFACT_MIGRATION,
    TASK_ARTIFACT_VERSION, TASK_SCHEMA_MIGRATION, TASK_SCHEMA_VERSION, is_commit_hash,
    offline_maintenance::{
        store_revisions, verify_db, verify_db_schema_at, verify_maintenance_db, verify_table_shape,
    },
    schema_tables,
};
use crate::workspace::config::MARKER;
use crate::workspace::init::{Installed, fd_path, sync_tree};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

// Keep the original barrier so older binaries also refuse to start during
// a later migration. The pinned SQL digest distinguishes the recorded step.
pub(super) const NAME: &str = "project-slug-migration.json";

pub(super) struct Migration {
    from: u32,
    to: u32,
    table: &'static str,
    sql: &'static str,
    commit: &'static str,
}

pub(super) const PROJECT_SLUGS: Migration = Migration {
    from: 1,
    to: PROJECT_SLUG_SCHEMA_VERSION,
    table: "projects",
    sql: PROJECT_SLUG_MIGRATION,
    commit: "Add shared Project slugs (schema 0002)",
};

pub(super) const TASK_SCHEMAS: Migration = Migration {
    from: PROJECT_SLUG_SCHEMA_VERSION,
    to: TASK_SCHEMA_VERSION,
    table: "task_schemas",
    sql: TASK_SCHEMA_MIGRATION,
    commit: "Add optional Task schema snapshots (schema 0003)",
};

pub(super) const TASK_ARTIFACTS: Migration = Migration {
    from: TASK_SCHEMA_VERSION,
    to: TASK_ARTIFACT_VERSION,
    table: "task_artifacts",
    sql: TASK_ARTIFACT_MIGRATION,
    commit: "Add named Task Artifact bindings (schema 0004)",
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    version: u8,
    workspace_id: String,
    root: (u64, u64),
    db: (u64, u64),
    base: String,
    descriptor_before: String,
    descriptor_after: String,
    digest: String,
    applied_at: String,
}

pub(super) fn require_idle(state: &ScopedDirectory) -> Result<(), HiveError> {
    if state.contains(c"project-slug-migration.json")? {
        return Err(interrupted());
    }
    Ok(())
}

pub(super) fn run(
    step: Migration,
    workspace: &Candidate,
    state: &ScopedDirectory,
    check_selection: &dyn Fn() -> Result<(), HiveError>,
) -> Result<Value, HiveError> {
    let store = recovery::Store::open(&workspace.root)?;
    let check_stopped = || {
        check_selection()?;
        check_stopped_store(workspace, state, &store, true)
    };
    check_stopped()?;
    if read_explicit(&workspace.root.path)?.storage_schema_version()
        != workspace.storage_schema_version()
    {
        return Err(interrupted());
    }
    let current = workspace.storage_schema_version();
    if current < step.from {
        let next = match current {
            1 => "migrate-project-slugs",
            PROJECT_SLUG_SCHEMA_VERSION => "migrate-task-schemas",
            _ => return Err(interrupted()),
        };
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            format!(
                "Apply storage upgrades in order. Run hive workspace {next} on the stopped schema {current} workspace next."
            ),
        ));
    }
    let scratch = tempfile::Builder::new()
        .prefix("hive-migration-")
        .tempdir()
        .map_err(io_error)?;
    let scratch_fd = File::open(scratch.path()).map_err(io_error)?;
    let installed = Installed::check(&scratch_fd)?;
    let db = fd_path(store.db.directory_file());

    let expected_digest = digest(step.sql.as_bytes());
    let previous_descriptor = descriptor(&workspace.root)?;
    let desired_descriptor = workspace.descriptor_with_schema(step.to);
    let desired_digest = digest(desired_descriptor.as_bytes());
    let entry = if let Some(entry) = pending::read_record(state, NAME)? {
        entry
    } else {
        let base = verify_db(&installed, &db, workspace.workspace_id(), current)?;
        if current >= step.to {
            return report(workspace, current, &base, "already-current");
        }
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| interrupted())?;
        let now = OffsetDateTime::from_unix_timestamp_nanos(
            i128::try_from(elapsed.as_nanos()).map_err(|_| interrupted())?,
        )
        .map_err(|_| interrupted())?;
        let created = Intent {
            version: 1,
            workspace_id: workspace.workspace_id().to_owned(),
            root: workspace.root.file_identity()?,
            db: store.db.file_identity()?,
            base,
            descriptor_before: digest(&previous_descriptor),
            descriptor_after: desired_digest.clone(),
            digest: expected_digest.clone(),
            applied_at: format!(
                "{} {:02}:{:02}:{:02}.{:06}",
                now.date(),
                now.hour(),
                now.minute(),
                now.second(),
                now.microsecond()
            ),
        };
        check_stopped()?;
        if descriptor(&workspace.root)? != previous_descriptor {
            return Err(interrupted());
        }
        let bytes = serde_json::to_vec(&created).map_err(|_| interrupted())?;
        pending::publish_record(state, NAME, &bytes)?
    };
    let intent: Intent = serde_json::from_slice(&entry.bytes).map_err(|_| interrupted())?;
    let current_digest = digest(&previous_descriptor);
    if intent.version != 1
        || intent.workspace_id != workspace.workspace_id()
        || intent.root != workspace.root.file_identity()?
        || intent.db != store.db.file_identity()?
        || intent.descriptor_after != desired_digest
        || intent.descriptor_before == intent.descriptor_after
        || intent.digest != expected_digest
        || !is_commit_hash(&intent.base)
        || !valid_timestamp(&intent.applied_at)
        || current > step.to
        || (current == step.from && current_digest != intent.descriptor_before)
        || (current == step.to && current_digest != intent.descriptor_after)
    {
        return Err(interrupted());
    }
    let check_original = || {
        check_stopped()?;
        if descriptor(&workspace.root)? != previous_descriptor {
            return Err(interrupted());
        }
        Ok(())
    };
    check_original()?;
    let revisions = store_revisions(&installed, &db)?;
    verify_db_schema_at(
        &installed,
        &db,
        &intent.base,
        workspace.workspace_id(),
        step.from,
    )?;
    if revisions.head == intent.base {
        if current != step.from {
            return Err(interrupted());
        }
        apply_schema(&step, &installed, &db, &intent, &check_original)?;
    }
    let commit = verify_db(&installed, &db, workspace.workspace_id(), step.to)?;
    if installed.query(
        &db,
        &format!(
            "SELECT parent_hash FROM dolt_commit_ancestors WHERE commit_hash = '{commit}' LIMIT 2"
        ),
    )? != [json!({"parent_hash": intent.base})]
        || !verify_extension(&step, &installed, &db, &intent, &commit)?
    {
        return Err(interrupted());
    }
    check_original()?;
    sync_tree(store.db.directory_file())?;
    if store_revisions(&installed, &db)?.head != commit {
        return Err(interrupted());
    }
    if current == step.from {
        publish_descriptor(
            &workspace.root,
            desired_descriptor.as_bytes(),
            &previous_descriptor,
        )?;
    } else {
        // A prior invocation may have stopped just after the descriptor rename.
        regular(&workspace.root, MARKER)?
            .sync_all()
            .map_err(io_error)?;
        sync(&workspace.root)?;
    }
    check_stopped()?;
    if descriptor(&workspace.root)?.as_slice() != desired_descriptor.as_bytes()
        || verify_db(&installed, &db, workspace.workspace_id(), step.to)? != commit
    {
        return Err(interrupted());
    }
    pending::clear_record(state, NAME, entry)?;
    report(workspace, step.to, &commit, "migrated")
}

fn apply_schema(
    step: &Migration,
    installed: &Installed<'_>,
    db: &Path,
    intent: &Intent,
    check_original: &dyn Fn() -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    verify_maintenance_db(installed, db)?;
    let revisions = store_revisions(installed, db)?;
    if revisions.head != intent.base
        || (revisions.staged != revisions.committed && revisions.staged != revisions.working)
    {
        return Err(interrupted());
    }
    if revisions.working == revisions.committed {
        check_original()?;
        installed.dolt(db, &["sql", "-q", step.sql], None)?;
    }
    let has_ledger = verify_extension(step, installed, db, intent, "WORKING")?;
    if !has_ledger {
        check_original()?;
        installed.dolt(
            db,
            &[
                "sql",
                "-q",
                &format!(
                    "INSERT INTO schema_migrations VALUES ({}, '{}', '{}')",
                    step.to, intent.digest, intent.applied_at,
                ),
            ],
            None,
        )?;
    }
    check_original()?;
    if store_revisions(installed, db)?.head != intent.base
        || !verify_extension(step, installed, db, intent, "WORKING")?
    {
        return Err(interrupted());
    }
    installed.dolt(db, &["add", step.table, "schema_migrations"], None)?;
    check_original()?;
    let revisions = store_revisions(installed, db)?;
    if revisions.head != intent.base
        || revisions.staged != revisions.working
        || !verify_extension(step, installed, db, intent, "STAGED")?
    {
        return Err(interrupted());
    }
    installed.prepare_dolt_restore()?;
    installed.dolt(
        db,
        &[
            "commit",
            "--author",
            "Hive <migration@hive.invalid>",
            "-m",
            step.commit,
        ],
        None,
    )?;
    Ok(())
}

/// An interrupted invocation can resume only the exact additive DDL or that
/// same DDL with its one ledger row, and never an unrelated row or table change.
fn verify_extension(
    step: &Migration,
    installed: &Installed<'_>,
    db: &Path,
    intent: &Intent,
    reference: &str,
) -> Result<bool, HiveError> {
    let base = &intent.base;
    let changes = installed.query(
        db,
        &format!(
            "SELECT from_table_name, to_table_name, diff_type, data_change, schema_change
             FROM DOLT_DIFF_SUMMARY('{base}', '{reference}') ORDER BY from_table_name LIMIT 3"
        ),
    )?;
    let (extension, assigned) = match step.to {
        PROJECT_SLUG_SCHEMA_VERSION => (
            json!({"from_table_name":"projects", "to_table_name":"projects", "diff_type":"modified",
                   "data_change":false, "schema_change":true}),
            format!(
                "SELECT EXISTS(SELECT 1 FROM projects AS OF '{reference}' WHERE slug IS NOT NULL) AS assigned"
            ),
        ),
        TASK_SCHEMA_VERSION | TASK_ARTIFACT_VERSION => (
            json!({"from_table_name":"", "to_table_name":step.table, "diff_type":"added",
                   "data_change":false, "schema_change":true}),
            format!(
                "SELECT EXISTS(SELECT 1 FROM {} AS OF '{reference}') AS assigned",
                step.table
            ),
        ),
        _ => return Err(interrupted()),
    };
    let ledger = json!({
        "from_table_name":"schema_migrations", "to_table_name":"schema_migrations", "diff_type":"modified",
        "data_change":true, "schema_change":false
    });
    let has_ledger = match changes.as_slice() {
        [change] if *change == extension => false,
        [first, second] if *first == extension && *second == ledger => true,
        _ => return Err(interrupted()),
    };
    // The exact diff excludes all other schema changes from the verified base.
    let (_, shape) = schema_tables(step.to)
        .find(|(table, _)| *table == step.table)
        .expect("pinned migration table");
    verify_table_shape(installed, db, reference, step.table, shape)?;
    let query = |reference: &str| {
        installed.query(
            db,
            &format!(
                "SELECT version, migration_digest, CAST(applied_at AS CHAR) AS applied_at
             FROM schema_migrations AS OF '{reference}' ORDER BY version LIMIT {LEDGER_LIMIT}"
            ),
        )
    };
    let mut expected = query(base)?;
    if has_ledger {
        expected.push(json!({
            "version": step.to, "migration_digest": intent.digest, "applied_at": intent.applied_at,
        }));
    }
    if query(reference)? != expected
        || installed.query(db, &assigned)? != [json!({"assigned": false})]
    {
        return Err(interrupted());
    }
    Ok(has_ledger)
}

fn publish_descriptor(
    root: &ScopedDirectory,
    desired: &[u8],
    previous: &[u8],
) -> Result<(), HiveError> {
    let mut stage = tempfile::Builder::new()
        .prefix(".hive-migration-descriptor-")
        .tempfile_in(at(root, ""))
        .map_err(io_error)?;
    require_private_file(stage.as_file())?;
    stage.write_all(desired).map_err(io_error)?;
    stage.as_file().sync_all().map_err(io_error)?;
    require_current_directory(root)?;
    if descriptor(root)? != previous {
        return Err(interrupted());
    }
    let name = stage
        .path()
        .file_name()
        .expect("staged descriptor name")
        .to_owned();
    rustix::fs::renameat_with(
        root.directory_file(),
        &name,
        root.directory_file(),
        MARKER,
        rustix::fs::RenameFlags::EXCHANGE,
    )
    .map_err(|error| io_error(error.into()))?;
    // Keep the displaced file if the comparison or sync is inconclusive.
    let checked = (|| {
        if root.read(&name)?.as_deref() != Some(previous) || descriptor(root)? != desired {
            return Err(interrupted());
        }
        require_current_directory(root)?;
        sync(root)
    })();
    if checked.is_err() {
        let _ = stage.keep();
    }
    checked
}

fn descriptor(root: &ScopedDirectory) -> Result<Vec<u8>, HiveError> {
    root.read(OsStr::new(MARKER))?.ok_or_else(interrupted)
}

fn valid_timestamp(value: &str) -> bool {
    if value.len() != 26 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        10 => byte == b' ',
        13 | 16 => byte == b':',
        19 => byte == b'.',
        _ => byte.is_ascii_digit(),
    })
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn interrupted() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "The storage schema transition is incomplete or differs from its recorded intent. Rerun the original workspace migration command on the stopped workspace. If it still fails, preserve the workspace and inspect the retained migration record.",
    )
}

fn report(
    workspace: &Candidate,
    version: u32,
    commit: &str,
    outcome: &str,
) -> Result<Value, HiveError> {
    Ok(json!({
        "workspace_id": workspace.workspace_id(),
        "workspace_root": json_path(&workspace.root.path)?,
        "storage_schema_version": version,
        "dolt_commit": commit,
        "outcome": outcome,
    }))
}
