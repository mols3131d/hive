//! Bootstrap-only actions and checks for a freshly initialized store.

use std::fs::{self, File};
use std::path::Path;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::directory::open_directory;
use super::{Installed, restrict_db_modes};
use crate::config_git::EMPTY_GIT_TREE;
use crate::dolt::{INITIAL_SCHEMA, STORAGE_SCHEMA_VERSION, is_commit_hash, offline_maintenance};
use crate::error::{ErrorCode, HiveError};

impl Installed<'_> {
    pub(crate) fn initialize_db(
        &self,
        db: &Path,
        workspace_id: &str,
    ) -> Result<(String, File), HiveError> {
        self.dolt(
            db,
            &[
                "init",
                "--initial-branch",
                "main",
                "--name",
                "Hive",
                "--email",
                "bootstrap@hive.invalid",
            ],
            None,
        )?;

        let native = open_directory(&db.join(".dolt"))?;
        let digest = format!("{:x}", Sha256::digest(INITIAL_SCHEMA));
        let mut sql = INITIAL_SCHEMA.to_vec();
        // These interpolations are an internally generated UUID, integer and digest.
        sql.extend_from_slice(format!(
            "\nINSERT INTO workspace_meta VALUES (1, '{workspace_id}');\n\
            INSERT INTO schema_migrations VALUES ({STORAGE_SCHEMA_VERSION}, '{digest}', UTC_TIMESTAMP(6));\n\
            INSERT INTO workspace_counters VALUES ('issue_number', 1);\n"
        ).as_bytes());
        let script = self.home.join("initial.sql");
        fs::write(&script, sql)
            .map_err(|_| super::io_error("Could not stage the initial migration."))?;
        let input = File::open(&script)
            .map_err(|_| super::io_error("Could not open the staged migration."))?;
        self.dolt(db, &["sql"], Some(input))?;
        self.dolt(db, &["add", "."], None)?;
        self.dolt(
            db,
            &[
                "commit",
                "--author",
                "Hive <bootstrap@hive.invalid>",
                "-m",
                "Initialize Hive workspace",
            ],
            None,
        )?;

        let commit = self.verify_initial_db(db, workspace_id, None)?;
        Ok((commit, native))
    }

    pub(super) fn verify_initial_db(
        &self,
        db: &Path,
        workspace_id: &str,
        expected_commit: Option<&str>,
    ) -> Result<String, HiveError> {
        let head = self.query(
            db,
            "SELECT ACTIVE_BRANCH() AS branch, DOLT_HASHOF('HEAD') AS revision",
        )?;
        let [row] = head.as_slice() else {
            return Err(unverified_initial_db());
        };
        let commit = row["revision"]
            .as_str()
            .filter(|hash| is_commit_hash(hash))
            .ok_or_else(unverified_initial_db)?;
        if row["branch"] != "main" || expected_commit.is_some_and(|expected| commit != expected) {
            return Err(unverified_initial_db());
        }

        let count = |table: &str| -> Result<_, HiveError> {
            self.query(db, &format!("SELECT COUNT(*) AS count FROM {table}"))
        };
        if count("dolt_status")? != [json!({"count": 0})]
            || count("dolt_log")? != [json!({"count": 2})]
        {
            return Err(unverified_initial_db());
        }
        let digest = format!("{:x}", Sha256::digest(INITIAL_SCHEMA));
        for (select, expected) in [
            (
                "singleton_id, workspace_id FROM workspace_meta",
                json!({"singleton_id": 1, "workspace_id": workspace_id}),
            ),
            (
                "version, migration_digest FROM schema_migrations",
                json!({"version": STORAGE_SCHEMA_VERSION, "migration_digest": digest}),
            ),
            (
                "name, next_value FROM workspace_counters",
                json!({"name": "issue_number", "next_value": 1}),
            ),
        ] {
            if self.query(db, &format!("SELECT {select} AS OF '{commit}' LIMIT 2"))? != [expected] {
                return Err(unverified_initial_db());
            }
        }
        offline_maintenance::verify_schema(self, db, commit, STORAGE_SCHEMA_VERSION)?;
        restrict_db_modes(db)?;
        Ok(commit.to_owned())
    }

    pub(super) fn initialize_assets(&self, assets: &Path) -> Result<(String, File), HiveError> {
        self.git(assets, &["init", "--initial-branch=main", "--template="])?;
        let native = open_directory(&assets.join(".git"))?;
        self.git(
            assets,
            &[
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Initialize Hive assets",
            ],
        )?;
        let commit = self.git(
            assets,
            &["rev-parse", "--verify", "refs/heads/main^{commit}"],
        )?;
        let commit = commit.trim();
        self.verify_initial_assets(assets, commit)?;
        Ok((commit.to_owned(), native))
    }

    fn verify_initial_assets(&self, assets: &Path, commit: &str) -> Result<(), HiveError> {
        if commit.len() != 40
            || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
            || self.git(assets, &["symbolic-ref", "HEAD"])?.trim() != "refs/heads/main"
            || self
                .git(assets, &["rev-parse", "--verify", "HEAD^{commit}"])?
                .trim()
                != commit
            || self.git(assets, &["rev-list", "--count", "HEAD"])?.trim() != "1"
            || self
                .git(assets, &["rev-parse", "--verify", "HEAD^{tree}"])?
                .trim()
                != EMPTY_GIT_TREE
            || !self.git(assets, &["ls-tree", "HEAD"])?.is_empty()
            || !self
                .git(assets, &["status", "--porcelain", "--untracked-files=all"])?
                .is_empty()
            || !self.git(assets, &["remote"])?.is_empty()
        {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "Could not verify the initial Git asset repository and commit.",
            ));
        }
        Ok(())
    }
}

fn unverified_initial_db() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "Could not verify the initial Dolt main commit, ledger, workspace identity, or counter.",
    )
}
