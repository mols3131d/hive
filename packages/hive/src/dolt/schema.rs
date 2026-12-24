//! Pinned storage schemas shared by live readers and offline maintenance.

use sha2::{Digest, Sha256};

use super::{Snapshot, incompatible_schema, query_rows};
use crate::error::HiveError;

// Fresh workspaces still use the pinned bootstrap schema.
pub(crate) const STORAGE_SCHEMA_VERSION: u32 = 1;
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

pub(crate) fn supported_storage_schema(version: u32) -> bool {
    matches!(
        version,
        STORAGE_SCHEMA_VERSION | PROJECT_SLUG_SCHEMA_VERSION
    )
}

pub(crate) fn schema_ledger(version: u32) -> Vec<(u32, String)> {
    let mut ledger = vec![(
        STORAGE_SCHEMA_VERSION,
        format!("{:x}", Sha256::digest(INITIAL_SCHEMA)),
    )];
    if version == PROJECT_SLUG_SCHEMA_VERSION {
        ledger.push((
            PROJECT_SLUG_SCHEMA_VERSION,
            format!("{:x}", Sha256::digest(PROJECT_SLUG_MIGRATION.as_bytes())),
        ));
    }
    ledger
}

pub(crate) fn schema_tables(version: u32) -> impl Iterator<Item = (&'static str, &'static str)> {
    initial_schema_tables().map(move |(table, digest)| {
        if version == PROJECT_SLUG_SCHEMA_VERSION && table == "projects" {
            (table, PROJECT_SLUG_SCHEMA_DIGEST.trim_end())
        } else {
            (table, digest)
        }
    })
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
            "ORDER BY version LIMIT 3",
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
