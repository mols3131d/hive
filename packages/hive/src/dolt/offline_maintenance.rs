use std::path::Path;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::{is_commit_hash, schema_ledger, schema_tables, table_shape};
use crate::error::{ErrorCode, HiveError};
use crate::workspace_init::Installed;

pub(crate) struct StoreRevisions {
    pub(crate) head: String,
    pub(crate) committed: String,
    pub(crate) staged: String,
    pub(crate) working: String,
}

pub(crate) fn store_revisions(
    installed: &Installed<'_>,
    db: &Path,
) -> Result<StoreRevisions, HiveError> {
    let rows = installed.query(
        db,
        concat!(
            "SELECT ACTIVE_BRANCH() AS branch, DOLT_HASHOF('HEAD') AS revision, ",
            "DOLT_HASHOF_DB('HEAD') AS head_root, DOLT_HASHOF_DB('STAGED') AS staged_root, ",
            "DOLT_HASHOF_DB('WORKING') AS work_root"
        ),
    )?;
    let rejected = || unverified("Could not verify the Dolt main revision or its roots.");
    let [row] = rows.as_slice() else {
        return Err(rejected());
    };
    let hash = |key: &str| {
        row[key]
            .as_str()
            .filter(|hash| is_commit_hash(hash))
            .map(str::to_owned)
            .ok_or_else(rejected)
    };
    if row["branch"] != "main" {
        return Err(rejected());
    }
    Ok(StoreRevisions {
        head: hash("revision")?,
        committed: hash("head_root")?,
        staged: hash("staged_root")?,
        working: hash("work_root")?,
    })
}

pub(crate) fn verify_maintenance_db(installed: &Installed<'_>, db: &Path) -> Result<(), HiveError> {
    let count =
        |table: &str| installed.query(db, &format!("SELECT COUNT(*) AS count FROM {table}"));
    let empty = [json!({"count": 0})];
    if installed.query(db, "SELECT is_merging FROM dolt_merge_status")?
        != [json!({"is_merging": false})]
        || count("dolt_conflicts")? != empty
        || count("dolt_constraint_violations")? != empty
    {
        return Err(unverified(
            "Dolt merges, conflicts and constraint violations require resolution before offline maintenance.",
        ));
    }
    if count("dolt_branches")? != [json!({"count": 1})]
        || count("dolt_remote_branches")? != empty
        || count("dolt_tags")? != empty
        || !installed
            .dolt(db, &["stash", "list"], None)?
            .trim()
            .is_empty()
    {
        return Err(unverified(
            "Offline maintenance supports only an unstashed Dolt main branch without tags or remote refs.",
        ));
    }
    if count("issue_claims")? != empty {
        return Err(unverified(
            "Active claims require resolution before offline maintenance.",
        ));
    }
    Ok(())
}

/// Compare an exact revision (also used for pinned working/staged inspection).
pub(crate) fn verify_db_schema_at(
    installed: &Installed<'_>,
    db: &Path,
    reference: &str,
    workspace_id: &str,
    storage_schema_version: u32,
) -> Result<(), HiveError> {
    if installed.query(
        db,
        &format!("SELECT singleton_id, workspace_id FROM workspace_meta AS OF '{reference}' LIMIT 2"),
    )? != [json!({"singleton_id": 1, "workspace_id": workspace_id})]
        || installed.query(
            db,
            &format!("SELECT version, migration_digest FROM schema_migrations AS OF '{reference}' ORDER BY version LIMIT 3"),
        )? != schema_ledger(storage_schema_version).into_iter().map(|(version, digest)| {
            json!({"version": version, "migration_digest": digest})
        }).collect::<Vec<_>>()
    {
        return Err(unverified("Could not verify the Dolt workspace identity or migration ledger."));
    }
    verify_schema(installed, db, reference, storage_schema_version)
}

pub(crate) fn verify_schema(
    installed: &Installed<'_>,
    db: &Path,
    commit: &str,
    storage_schema_version: u32,
) -> Result<(), HiveError> {
    let tables = installed.query(db, &format!("SHOW FULL TABLES AS OF '{commit}'"))?;
    if tables.len() != schema_tables(storage_schema_version).count() {
        return Err(unverified_initial_db());
    }
    for (table, digest) in schema_tables(storage_schema_version) {
        verify_table_shape(installed, db, commit, table, digest)?;
    }
    Ok(())
}

pub(crate) fn verify_table_shape(
    installed: &Installed<'_>,
    db: &Path,
    reference: &str,
    table: &str,
    digest: &str,
) -> Result<(), HiveError> {
    let rows = installed.query(
        db,
        &format!("SHOW CREATE TABLE {table} AS OF '{reference}'"),
    )?;
    if !matches!(rows.as_slice(), [row] if row["Table"] == table
        && row["Create Table"].as_str().is_some_and(|sql|
            format!("{:x}", Sha256::digest(table_shape(sql))) == digest))
    {
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            format!("The definition of {table} differs from the pinned storage schema."),
        ));
    }
    Ok(())
}

pub(crate) fn verify_db(
    installed: &Installed<'_>,
    db: &Path,
    workspace_id: &str,
    storage_schema_version: u32,
) -> Result<String, HiveError> {
    let revisions = store_revisions(installed, db)?;
    if revisions.staged != revisions.committed
        || revisions.working != revisions.committed
        || installed.query(db, "SELECT COUNT(*) AS count FROM dolt_status")?
            != [json!({"count": 0})]
    {
        return Err(HiveError::new(
            ErrorCode::DirtyConflict,
            "The Dolt database has staged or working changes.",
        ));
    }
    verify_maintenance_db(installed, db)?;
    verify_db_schema_at(
        installed,
        db,
        &revisions.head,
        workspace_id,
        storage_schema_version,
    )?;
    Ok(revisions.head)
}

pub(crate) fn unverified_initial_db() -> HiveError {
    unverified(
        "Could not verify the initial Dolt main commit, ledger, workspace identity, or counter.",
    )
}

fn unverified(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::AuthorityUnverified, message)
}

/// A valid current graph alone can hide a removed receipt, a reused Issue
/// number or a rolled-back allocator. Return the number of original receipts
/// to verify against their introduction commits on a private copy.
pub(crate) fn verify_transfer_history(
    installed: &Installed<'_>,
    db: &Path,
    revision: &str,
) -> Result<usize, HiveError> {
    let invalid =
        || unverified("Retained receipts, Issue numbers or counter history could not be verified.");
    if !is_commit_hash(revision) {
        return Err(invalid());
    }
    let mut receipts = None;
    for (table, violation) in [
        ("operation_receipts",
            "diff_type <> 'added'
             OR NOT (CAST(to_base_commit AS BINARY) <=> CAST(from_commit AS BINARY))
             OR to_commit IN (SELECT commit_hash FROM dolt_commit_ancestors WHERE parent_index > 0)"),
        ("issues",
            "diff_type = 'removed' OR (diff_type = 'modified' AND
             (NOT (from_number <=> to_number) OR NOT (CAST(from_id AS BINARY) <=> CAST(to_id AS BINARY))))"),
        ("workspace_counters",
            "diff_type = 'removed' OR (diff_type = 'modified' AND
             (to_next_value < from_next_value OR NOT (CAST(from_name AS BINARY) <=> CAST(to_name AS BINARY))))"),
    ] {
        // Dolt may end a diff at a historical schema boundary with a warning.
        // Inspect diagnostics on the same session before another query runs.
        let sql = format!(
            "SELECT COUNT(CASE WHEN {violation} THEN 1 END) AS invalid, COUNT(*) AS changes,
             COUNT(CASE WHEN diff_type = 'added' THEN 1 END)
                <> (SELECT COUNT(*) FROM {table} AS OF '{revision}') AS incomplete
             FROM dolt_diff_{table} AS OF '{revision}'; SHOW WARNINGS LIMIT 1;"
        );
        let output = installed.dolt(db, &["sql", "-r", "json", "-q", &sql], None)?;
        let results = serde_json::Deserializer::from_str(&output)
            .into_iter::<serde_json::Value>().collect::<Result<Vec<_>, _>>().map_err(|_| invalid())?;
        let changes = results.first().and_then(|value| value["rows"][0]["changes"].as_u64())
            .ok_or_else(invalid)?;
        if results != [json!({"rows":[{"invalid":0,"changes":changes,"incomplete":false}]}), json!({})] {
            return Err(invalid());
        }
        if table == "operation_receipts" {
            receipts = Some(usize::try_from(changes).map_err(|_| invalid())?);
        }
    }
    receipts.ok_or_else(invalid)
}
