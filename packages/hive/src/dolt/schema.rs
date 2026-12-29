//! Pinned storage schemas shared by live readers and offline maintenance.

use sha2::{Digest, Sha256};

use super::{Snapshot, incompatible_schema, query_rows};
use crate::error::HiveError;

pub(crate) const STORAGE_SCHEMA_VERSION: u32 = TASK_ARTIFACT_VERSION;
pub(crate) const TASK_ARTIFACT_VERSION: u32 = 4;
pub(crate) const TASK_ARTIFACT_MIGRATION: &str =
    include_str!("../../assets/schema/dolt/0004_task_artifacts.sql");
const TASK_ARTIFACT_DIGEST: &str =
    include_str!("../../assets/schema/dolt/0004_task_artifacts.sha256");
pub(crate) const TASK_SCHEMA_VERSION: u32 = 3;
pub(crate) const TASK_SCHEMA_MIGRATION: &str =
    include_str!("../../assets/schema/dolt/0003_task_schemas.sql");
const TASK_SCHEMA_DIGEST: &str = include_str!("../../assets/schema/dolt/0003_task_schemas.sha256");
pub(crate) const PROJECT_SLUG_SCHEMA_VERSION: u32 = 2;
pub(crate) const PROJECT_SLUG_MIGRATION: &str =
    include_str!("../../assets/schema/dolt/0002_project_slug.sql");
const PROJECT_SLUG_SCHEMA_DIGEST: &str =
    include_str!("../../assets/schema/dolt/0002_projects.sha256");
pub(crate) const INITIAL_SCHEMA: &[u8] =
    include_bytes!("../../assets/schema/dolt/0001_initial.sql");
const INITIAL_SCHEMA_MANIFEST: &str = include_str!("../../assets/schema/dolt/0001_schema.sha256");

fn initial_schema_tables() -> impl Iterator<Item = (&'static str, &'static str)> {
    INITIAL_SCHEMA_MANIFEST.lines().map(|entry| {
        let (digest, table) = entry
            .split_once("  ")
            .expect("schema manifest digest and table");
        (table, digest)
    })
}

pub(crate) const MIGRATIONS: &[(u32, &[u8])] = &[
    (1, INITIAL_SCHEMA),
    (
        PROJECT_SLUG_SCHEMA_VERSION,
        PROJECT_SLUG_MIGRATION.as_bytes(),
    ),
    (TASK_SCHEMA_VERSION, TASK_SCHEMA_MIGRATION.as_bytes()),
    (TASK_ARTIFACT_VERSION, TASK_ARTIFACT_MIGRATION.as_bytes()),
];
// Read one past the last known version so later, unsupported entries cannot hide.
pub(crate) const LEDGER_LIMIT: usize = MIGRATIONS.len() + 1;

pub(crate) fn supported_storage_schema(version: u32) -> bool {
    MIGRATIONS.iter().any(|&(number, _)| number == version)
}

pub(crate) fn schema_ledger(version: u32) -> Vec<(u32, String)> {
    MIGRATIONS
        .iter()
        .copied()
        .take_while(|&(number, _)| number <= version)
        .map(|(number, sql)| (number, format!("{:x}", Sha256::digest(sql))))
        .collect()
}

const ADDED_TABLES: &[(u32, &str, &str)] = &[
    (TASK_SCHEMA_VERSION, "task_schemas", TASK_SCHEMA_DIGEST),
    (
        TASK_ARTIFACT_VERSION,
        "task_artifacts",
        TASK_ARTIFACT_DIGEST,
    ),
];

pub(crate) fn schema_tables(version: u32) -> impl Iterator<Item = (&'static str, &'static str)> {
    initial_schema_tables()
        .map(move |(table, digest)| {
            if version >= PROJECT_SLUG_SCHEMA_VERSION && table == "projects" {
                (table, PROJECT_SLUG_SCHEMA_DIGEST.trim_end())
            } else {
                (table, digest)
            }
        })
        .chain(
            ADDED_TABLES
                .iter()
                .filter_map(move |&(since, name, digest)| {
                    (version >= since).then_some((name, digest.trim_end()))
                }),
        )
}

pub(crate) fn table_shape(definition: &str) -> &str {
    // The migration inherits the table-default collation. Preserve the charset and all column clauses.
    if let Some((shape, collation)) = definition.rsplit_once(" COLLATE=")
        && shape.ends_with(" DEFAULT CHARSET=utf8mb4")
        && collation.strip_prefix("utf8mb4_").is_some_and(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
    {
        shape
    } else {
        definition
    }
}

impl Snapshot {
    pub(super) fn verify_schema(&mut self) -> Result<(), HiveError> {
        let tables: Vec<(String, String)> = query_rows(
            &mut self.connection,
            format!("SHOW FULL TABLES AS OF '{}'", self.commit),
        )?;
        for (required, _) in initial_schema_tables() {
            if !tables
                .iter()
                .any(|(name, kind)| name == required && kind == "BASE TABLE")
            {
                return Err(incompatible_schema(format!(
                    "The committed schema is missing required table {required}."
                )));
            }
        }
        let ledger: Vec<(u32, String)> = self.rows(
            "schema_migrations",
            "version, migration_digest",
            &format!("ORDER BY version LIMIT {LEDGER_LIMIT}"),
        )?;
        let version = ledger.last().map(|(version, _)| *version);
        self.storage_schema_version = version
            .filter(|version| {
                supported_storage_schema(*version) && ledger == schema_ledger(*version)
            })
            .ok_or_else(|| {
                incompatible_schema(
                    "The committed migration ledger does not match a supported storage schema.",
                )
            })?;
        for &(since, table, _) in ADDED_TABLES {
            let present = tables
                .iter()
                .any(|(name, kind)| name == table && kind == "BASE TABLE");
            if present != (self.storage_schema_version >= since) {
                return Err(incompatible_schema(format!(
                    "The committed {table} table and migration ledger disagree."
                )));
            }
        }
        Ok(())
    }

    pub(super) fn verify_table_definitions(&mut self) -> Result<(), HiveError> {
        for (table, expected_digest) in schema_tables(self.storage_schema_version) {
            let definitions: Vec<(String, String)> = query_rows(
                &mut self.connection,
                format!("SHOW CREATE TABLE {table} AS OF '{}'", self.commit),
            )?;
            if !matches!(definitions.as_slice(), [(name, sql)]
                if name == table && format!("{:x}", Sha256::digest(table_shape(sql))) == expected_digest)
            {
                return Err(incompatible_schema(format!(
                    "The committed definition of {table} differs from storage schema version {}.",
                    self.storage_schema_version,
                )));
            }
        }
        Ok(())
    }
}

#[test]
fn storage_upgrades_preserve_published_sql_digests() {
    // Check against previously shipped ledgers even when fixtures rebuild
    // their synthetic databases from this checkout's SQL.
    let initial = (
        1,
        "f294d7849fce355e528c8a1179f5515c9bc230914556aa1e3b19208e02a579bd".to_owned(),
    );
    let slugs = (
        2,
        "db89c0b36a93173ba46dbdefdc4a3568262cbdaacb9d0393bc620df07c30f242".to_owned(),
    );
    let snapshots = (
        3,
        "bdf93cbc09e13acca065a6bc2b62729f3d0a27909c5b480fe4e6d6c5d6e655fb".to_owned(),
    );
    assert_eq!(schema_ledger(1), std::slice::from_ref(&initial));
    let legacy = [initial, slugs, snapshots];
    assert_eq!(schema_ledger(2), &legacy[..2]);
    assert_eq!(schema_ledger(3), legacy);
    let fresh = schema_ledger(STORAGE_SCHEMA_VERSION);
    assert_eq!(&fresh[..3], legacy);
    assert_eq!(fresh[3].0, 4);
}
