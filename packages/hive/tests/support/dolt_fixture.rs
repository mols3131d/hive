use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
pub(crate) const SCHEMA: &str = include_str!("../../assets/schema/dolt/0001_initial.sql");
pub(crate) const CASE_INSENSITIVE: &str = "utf8mb4_0900_ai_ci";
pub(crate) const DATABASE: &str = "fixture_db";
pub(crate) fn id(number: u32) -> String {
    format!("01900000-0000-7000-8000-{number:012x}")
}

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    pub(crate) dolt: PathBuf,
    pub(crate) password: String,
    pub(crate) server: Option<Child>,
    pub(crate) port: u16,
}

impl Fixture {
    pub(crate) fn initialize(seed: &str) -> Self {
        let dolt = PathBuf::from(
            std::env::var_os("HIVE_DOLT_BIN")
                .expect("point HIVE_DOLT_BIN at the pinned Dolt binary"),
        );
        assert!(dolt.is_absolute(), "HIVE_DOLT_BIN must be an absolute path");
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("hive-dolt-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = Self {
            root,
            dolt,
            password: format!("fixture-password-{nonce:x}"),
            server: None,
            port: 0,
        };
        fs::create_dir(fixture.root.join("home")).unwrap();
        fs::create_dir(fixture.root.join(DATABASE)).unwrap();
        assert_eq!(
            fixture.local(&["version"], None).trim(),
            "dolt version 2.7.6"
        );
        fixture.local(
            &[
                "init",
                "--initial-branch",
                "main",
                "--name",
                "Fixture",
                "--email",
                "fixture@example.invalid",
            ],
            None,
        );
        fixture.local(
            &["config", "--local", "--add", "user.name", "Fixture"],
            None,
        );
        fixture.local(
            &[
                "config",
                "--local",
                "--add",
                "user.email",
                "fixture@example.invalid",
            ],
            None,
        );
        fixture.local(&["sql"], Some(seed));
        fixture.local(&["add", "."], None);
        fixture.local(&["commit", "-m", "Synthetic baseline"], None);
        fixture
    }

    pub(crate) fn dolt_command(&self) -> Command {
        let home = self.root.join("home");
        let mut command = Command::new(&self.dolt);
        command
            .current_dir(self.root.join(DATABASE))
            .env_clear()
            .env("HOME", &home)
            .env("DOLT_ROOT_PATH", &home)
            .env("DOLT_DISABLE_VERSION_CHECKS", "true")
            .env("DOLT_DISABLE_EVENT_FLUSH", "true");
        command
    }

    pub(crate) fn local(&self, args: &[&str], input: Option<&str>) -> String {
        self.local_at(&self.root.join(DATABASE), args, input)
    }

    pub(crate) fn local_at(
        &self,
        directory: &std::path::Path,
        args: &[&str],
        input: Option<&str>,
    ) -> String {
        let mut child = self
            .dolt_command()
            .current_dir(directory)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).replace(&self.password, "<redacted>");
        assert!(output.status.success(), "Dolt {} failed: {stderr}", args[0]);
        String::from_utf8(output.stdout).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(crate) fn seed_sql(collation: &str) -> String {
    let schema_digest = format!("{:x}", Sha256::digest(SCHEMA.as_bytes()));
    let workspace = id(1);
    let area = id(2);
    let subarea = id(3);
    let revision = id(4);
    let parent = id(10);
    let child = id(11);
    let prerequisite = id(12);
    let dependent = id(13);
    let claim = id(14);
    let bot = id(15);
    format!(
        "ALTER DATABASE {DATABASE} COLLATE {collation};
         {SCHEMA}
         INSERT INTO workspace_meta VALUES (1, '{workspace}');
         INSERT INTO schema_migrations VALUES (1, '{schema_digest}', UTC_TIMESTAMP(6));
         INSERT INTO workspace_counters VALUES ('issue_number', 5);
         INSERT INTO areas (id, slug, name, revision) VALUES ('{area}', 'root', 'Root', '{revision}');
         INSERT INTO areas (id, parent_id, slug, name, revision)
           VALUES ('{subarea}', '{area}', 'child', 'Child', '{revision}');
         INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at) VALUES
           ('{parent}', 1, '{area}', 'Parent', 'epic', 'todo', '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
           ('{prerequisite}', 3, '{area}', 'Prerequisite', 'task', 'todo', '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
           ('{dependent}', 4, '{subarea}', 'Dependent', 'task', 'todo', '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO issues (id, number, area_id, parent_id, title, type, status, revision, created_at, updated_at) VALUES
           ('{child}', 2, '{subarea}', '{parent}', 'Child', 'task', 'in-progress', '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE issues SET status='done', closed_at=UTC_TIMESTAMP(6), closed_by_ref='fixture-reviewer', resolution_note='Accepted'
           WHERE id='{prerequisite}';
         INSERT INTO issue_dependencies VALUES ('{child}', '{prerequisite}'), ('{dependent}', '{prerequisite}');
         INSERT INTO issue_claims VALUES ('{child}', '{claim}', 'fixture-holder', UTC_TIMESTAMP(6));
         INSERT INTO bots (id, slug, display_name, revision) VALUES ('{bot}', 'fixture', 'Fixture', '{revision}');"
    )
}

#[cfg(target_os = "linux")]
mod registration {
    use super::*;
    use serde_json::Value;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;
    pub(crate) fn register_fixture(fixture: &Fixture, workspace: &Path, state: &Path) -> Value {
        register_fixture_with_id(fixture, workspace, state, &id(1))
    }

    pub(crate) fn register_fixture_with_id(
        fixture: &Fixture,
        workspace: &Path,
        state: &Path,
        workspace_id: &str,
    ) -> Value {
        fs::DirBuilder::new().mode(0o700).create(workspace).unwrap();
        fs::rename(fixture.root.join(DATABASE), workspace.join("db")).unwrap();
        fs::write(
        workspace.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {workspace_id}\nschema_version: 1\npolicy_revision: {}\n",
            "a".repeat(40)
        ),
    )
    .unwrap();
        register_fixture_root(workspace, state, workspace_id)
    }

    // Only records authority inside the disposable fixture's own XDG state.
    pub(crate) fn register_fixture_root(
        workspace: &Path,
        state: &Path,
        workspace_id: &str,
    ) -> Value {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state)
            .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(state.join("lock"))
            .unwrap();
        let registration = state.join("active-root.json");
        let registered_root = serde_json::json!({
            "version": 2,
            "workspace_id": workspace_id,
            "workspace_root": workspace
        });
        fs::write(registration, registered_root.to_string()).unwrap();
        registered_root
    }
}
#[cfg(target_os = "linux")]
pub(crate) use registration::*;
