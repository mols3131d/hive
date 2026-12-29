//! Verify stopped schema upgrades from 2 through 4.

use super::project_slug::{fail, init, init_v1, interrupt_migration};
use super::task_storage::migration;
use super::*;

#[test]
#[ignore = "requires pinned Dolt and process fault injection in isolated Linux workspaces"]
fn task_schema_migration_resumes_only_the_recorded_empty_extension() {
    let device = Device::new("task-migration");
    let root = device.fixture.dir("legacy");
    let id = init_v1(&device, &root);
    task_storage::seed(&device, &root);
    let state = device.fixture.0.join("state/hive/workspaces").join(&id);
    let marker = state.join("project-slug-migration.json");
    let migrate = migration(&root);
    let slugs = project_slug::migration(&root);
    let sql = |query: &str| device.sql(&root, query);
    let head = || sql("SELECT DOLT_HASHOF('HEAD') AS revision")["rows"][0]["revision"].clone();

    fail(&device, &device.repo, &migrate, "SCHEMA_INCOMPATIBLE");
    assert!(!marker.exists());
    let base = device.hive(&device.repo, &slugs, 0)["data"]["dolt_commit"].clone();
    let held = fs::File::open(state.join("lock")).unwrap();
    held.try_lock().unwrap();
    fail(&device, &device.repo, &migrate, "LOCK_BUSY");
    drop(held);
    sql("UPDATE workspace_counters SET next_value = 11");
    fail(&device, &device.repo, &migrate, "DIRTY_CONFLICT");
    assert!(!marker.exists());
    assert_eq!(head(), base);
    sql("UPDATE workspace_counters SET next_value = 10");

    let interrupt = |phase| {
        interrupt_migration(
            &device,
            &root,
            phase,
            &migrate,
            "CREATE TABLE task_schemas",
            3,
        );
        assert!(marker.is_file(), "{phase}");
        let report = device.hive(
            &device.repo,
            &["workspace", "status", "--workspace", path(&root)],
            0,
        );
        assert_eq!(report["data"]["state"], "schema_migration_required");
        assert_eq!(
            report["data"]["storage_schema_version"],
            if phase == "descriptor" { 3 } else { 2 }
        );
    };
    interrupt("ddl");
    let intent = fs::read(&marker).unwrap();
    fail(&device, &device.repo, &slugs, "AUTHORITY_UNVERIFIED");
    fail(
        &device,
        &device.repo,
        &[
            "workspace",
            "start",
            "--workspace",
            path(&root),
            "--dolt-bin",
            path(&device.dolt),
            "--port",
            "12345",
        ],
        "AUTHORITY_UNVERIFIED",
    );
    fail(
        &device,
        &device.repo,
        &[
            "backup",
            "create",
            "--workspace",
            path(&root),
            "--destination",
            path(&device.fixture.0.join("blocked")),
        ],
        "AUTHORITY_UNVERIFIED",
    );

    // Do not absorb even a valid snapshot into a resumed migration.
    sql(&format!(
        "INSERT INTO task_schemas VALUES ('{ISSUE}', '{{\"name\":\"example\",\"artifacts\":[\"plan.md\"],\"skills\":[\"plan\"]}}');"
    ));
    let dirty = sql("SELECT DOLT_HASHOF_DB('WORKING') AS revision");
    fail(&device, &device.repo, &migrate, "AUTHORITY_UNVERIFIED");
    assert_eq!(sql("SELECT DOLT_HASHOF_DB('WORKING') AS revision"), dirty);
    assert_eq!(fs::read(&marker).unwrap(), intent);
    sql("DELETE FROM task_schemas;");

    interrupt("add");
    assert_eq!(head(), base);
    assert_eq!(
        sql("SELECT table_name, staged FROM dolt_status ORDER BY table_name")["rows"],
        json!([
            {"table_name":"schema_migrations", "staged":1},
            {"table_name":"task_schemas", "staged":1}
        ])
    );
    interrupt("commit");
    let commit = head();
    assert_ne!(commit, base);
    interrupt("descriptor");
    assert_eq!(fs::read(&marker).unwrap(), intent);
    let resumed = device.hive(&device.repo, &migrate, 0);
    assert_eq!(resumed["data"]["outcome"], "migrated");
    assert_eq!(resumed["data"]["dolt_commit"], commit);
    assert!(!marker.exists());
    assert_eq!(
        sql(
            "SELECT parent_hash FROM dolt_commit_ancestors WHERE commit_hash = DOLT_HASHOF('HEAD')"
        )["rows"],
        json!([{"parent_hash": base}])
    );
    for command in [migrate, slugs] {
        let retry = device.hive(&device.repo, &command, 0);
        assert_eq!(retry["data"]["outcome"], "already-current");
        assert_eq!(retry["data"]["storage_schema_version"], 3);
        assert_eq!(retry["data"]["dolt_commit"], commit);
    }

    let documents = [
        "workspace",
        "migrate-task-artifacts",
        "--workspace",
        path(&root),
    ];
    interrupt_migration(
        &device,
        &root,
        "commit",
        &documents,
        "CREATE TABLE task_artifacts",
        4,
    );
    let upgraded = head();
    assert_ne!(upgraded, commit);
    fail(&device, &device.repo, &migrate, "AUTHORITY_UNVERIFIED");
    for outcome in ["migrated", "already-current"] {
        let response = device.hive(&device.repo, &documents, 0);
        assert_eq!(response["data"]["storage_schema_version"], 4);
        assert_eq!(response["data"]["outcome"], outcome);
        assert_eq!(response["data"]["dolt_commit"], upgraded);
    }
    let fresh = device.fixture.dir("fresh");
    init(&device, &fresh);
    for query in [
        "SELECT version, migration_digest FROM schema_migrations ORDER BY version",
        "SHOW CREATE TABLE projects",
        "SHOW CREATE TABLE task_schemas",
        "SHOW CREATE TABLE task_artifacts",
        "SELECT COUNT(*) AS snapshots FROM task_schemas",
    ] {
        assert_eq!(sql(query), device.sql(&fresh, query), "{query}");
    }
    sql("INSERT INTO schema_migrations VALUES (5, REPEAT('0',64), UTC_TIMESTAMP(6));
         CALL DOLT_COMMIT('-am','Unsupported future migration', '--author', 'Fixture <fixture@example.invalid>');");
    fail(&device, &device.repo, &migrate, "AUTHORITY_UNVERIFIED");
    assert!(!marker.exists());
}
