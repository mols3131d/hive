//! Stopped-workspace upgrades and synthetic handoff of historical work records.

use super::*;
use first_ready::Request;
use project_slug::{backup, init_v1, register_device_fixture, restore, with_running};

const BUG: &str = "01900000-0000-7000-8000-000000000010";
const LABEL: &str = "01900000-0000-7000-8000-000000000011";
const RESOURCE: &str = "01900000-0000-7000-8000-000000000012";
const ARTIFACT: &str = "01900000-0000-7000-8000-000000000013";

pub(super) fn migration(root: &Path) -> [&str; 4] {
    [
        "workspace",
        "migrate-task-schemas",
        "--workspace",
        path(root),
    ]
}

pub(super) fn seed(device: &Device, root: &Path) {
    device.sql(root, &format!(
        "INSERT INTO areas (id, slug, name, revision) VALUES
            ('{AREA}', 'quality', 'Quality', '{REV}'), ('{OTHER_AREA}', 'docs', 'Docs', '{REV}');
         INSERT INTO projects (id, name, status, revision)
            VALUES ('{PROJECT}', 'Legacy', 'active', '{REV}');
         INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at) VALUES
            ('{PARENT}', 3, '{AREA}', 'Plan', 'epic', 'todo', 'Plan ready', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
            ('{ISSUE}', 7, '{AREA}', 'Check', 'task', 'todo', 'Checked', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
            ('{BUG}', 9, '{AREA}', 'Fix', 'bug', 'todo', 'Fixed', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE issues SET parent_id='{PARENT}' WHERE id='{ISSUE}';
         INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}');
         INSERT INTO issue_dependencies VALUES ('{BUG}', '{ISSUE}');
         INSERT INTO labels (id, name, revision) VALUES ('{LABEL}', 'review', '{REV}');
         INSERT INTO issue_labels VALUES ('{ISSUE}', '{LABEL}');
         INSERT INTO resources (id, kind, name, uri, revision)
            VALUES ('{RESOURCE}', 'issue', 'External issue', 'https://example.invalid/issues/7', '{REV}');
         INSERT INTO issue_resources VALUES ('{ISSUE}', '{RESOURCE}'), ('{BUG}', '{RESOURCE}');
         INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
            VALUES ('{ARTIFACT}', 'report', 'plan.md', 'Original text', 'author', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO artifact_issues VALUES ('{ARTIFACT}', '{ISSUE}');
         UPDATE workspace_counters SET next_value=10 WHERE name='issue_number';
         CALL DOLT_COMMIT('-am', 'Synthetic v1 work', '--author', 'Fixture <fixture@example.invalid>');"
    ));
}

fn show(device: &Device, root: &Path, selector: &str) -> Value {
    device.hive(
        &device.repo,
        &["issue", "show", selector, "--workspace", path(root)],
        0,
    )["data"]
        .clone()
}

fn retained_rows(device: &Device, root: &Path) -> [Value; 7] {
    [
        "issues ORDER BY number",
        "workspace_counters",
        "issue_updates ORDER BY id",
        "operation_receipts ORDER BY request_id",
        "artifacts",
        "resources",
        "issue_resources ORDER BY issue_id",
    ]
    .map(|query| {
        let rows = device.sql(root, &format!("SELECT * FROM {query}"));
        assert!(
            rows["rows"].as_array().is_some_and(|v| !v.is_empty()),
            "{query}: {rows}"
        );
        rows
    })
}

fn require_claim_release(device: &Device, root: &Path, v1: &Value) -> Value {
    let write = |args: &[&str]| Request::preview(device, root, args).confirm(device);
    let holder = "trial-planner";
    let claim = with_running(device, root, |_| {
        assert_eq!(&show(device, root, "#7"), v1);
        write(&[
            "issue",
            "claim",
            ISSUE,
            "--area",
            AREA,
            "--holder",
            holder,
            "--if-match",
            &format!("{ISSUE}={REV}"),
        ])
    });
    let state = || {
        device.sql(
            root,
            "SELECT *, DOLT_HASHOF('HEAD') AS head, DOLT_HASHOF_DB('WORKING') AS working,
             DOLT_HASHOF_DB('STAGED') AS staged FROM issue_claims",
        )
    };
    let claimed = state();
    let row = &claimed["rows"][0];
    assert_eq!(row["issue_id"], ISSUE);
    assert_eq!(row["claim_id"], claim["result"]["claim_id"]);
    assert_eq!(row["holder_ref"], holder);
    assert_eq!(row["head"], claim["confirmed_commit"]);
    device.error(&device.repo, &migration(root), 7, "AUTHORITY_UNVERIFIED");
    assert_eq!(state(), claimed);

    let stopped = device.sql(
        root,
        "SELECT DATE_FORMAT(UTC_TIMESTAMP(6), '%Y-%m-%dT%H:%i:%s.%fZ') AS observed",
    );
    with_running(device, root, |_| {
        let released = write(&[
            "issue",
            "release",
            ISSUE,
            "--area",
            AREA,
            "--holder",
            holder,
            "--claim",
            row["claim_id"].as_str().unwrap(),
            "--if-match",
            &format!(
                "{ISSUE}={}",
                claim["result"]["issue_revision"].as_str().unwrap()
            ),
            "--stop-evidence",
            "fixture-stop",
            "--stop-source-ref",
            "fixture-host",
            "--stopped-at",
            stopped["rows"][0]["observed"].as_str().unwrap(),
            "--reason",
            "Synthetic execution stopped",
        ]);
        let shown = show(device, root, "#7");
        assert_eq!(
            shown["issue"]["revision"],
            released["result"]["issue_revision"]
        );
        assert_eq!(shown["issue"]["status"], "todo");
        assert_eq!(shown["updates"]["items"].as_array().unwrap().len(), 2);
        shown
    })
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn task_storage_preserves_work_history_receipts_and_next_number_across_handoff() {
    let a = Device::new("task-source");
    let source = a.fixture.dir("source");
    let workspace = init_v1(&a, &source);
    seed(&a, &source);
    let (create, confirmed, v1) = with_running(&a, &source, |_| {
        let create = Request::preview(
            &a,
            &source,
            &[
                "issue",
                "create",
                "--area",
                OTHER_AREA,
                "--type",
                "feature",
                "--title",
                "Legacy feature",
            ],
        );
        let confirmed = create.confirm(&a);
        assert_eq!(confirmed["result"]["number"], 10);
        let shown = show(&a, &source, ISSUE);
        let issue = &shown["issue"];
        assert_eq!(issue["id"], ISSUE);
        assert_eq!(issue["number"], 7);
        assert_eq!(issue["area_id"], AREA);
        assert_eq!(issue["parent_id"], PARENT);
        assert_eq!(issue["type"], "task");
        for (key, id) in [
            ("projects", PROJECT),
            ("dependents", BUG),
            ("labels", LABEL),
            ("resources", RESOURCE),
            ("artifacts", ARTIFACT),
        ] {
            assert_eq!(shown[key]["items"], json!([id]));
        }
        (create, confirmed, shown)
    });

    // Deliberately leave a gap so recomputing max(number) + 1 loses the reservation.
    a.sql(&source, "UPDATE workspace_counters SET next_value=42 WHERE name='issue_number';
        CALL DOLT_COMMIT('-am', 'Reserve work numbers', '--author', 'Fixture <fixture@example.invalid>');");
    let v2 = a.hive(&a.repo, &project_slug::migration(&source), 0);
    assert_eq!(v2["data"]["storage_schema_version"], 2);
    let before = require_claim_release(&a, &source, &v1);
    let retained = retained_rows(&a, &source);
    let migrated = a.hive(&a.repo, &migration(&source), 0);
    assert_eq!(migrated["data"]["storage_schema_version"], 3);
    assert_eq!(migrated["data"]["outcome"], "migrated");
    assert_eq!(retained_rows(&a, &source), retained);
    assert_eq!(
        a.sql(&source, "SELECT COUNT(*) AS total FROM task_schemas")["rows"][0]["total"],
        0
    );
    with_running(&a, &source, |_| {
        let replay = create.decide(&a, "allow", 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        for key in ["result", "confirmed_commit"] {
            assert_eq!(replay["data"][key], confirmed[key]);
        }
        assert_eq!(show(&a, &source, ISSUE), before);
    });

    // Stage a single explicit selection in the disposable store. The CLI still
    // previews schemas; it does not yet write Task records.
    let schema = &a.hive(
        &a.repo,
        &[
            "config",
            "task-schema",
            "--builtin",
            "hivetask-rpi-lite",
            "--skill",
            "copy-review",
        ],
        0,
    )["data"]["schema"];
    assert_eq!(
        schema,
        &json!({
            "name": "hivetask-rpi-lite",
            "artifacts": ["plan.md", "result.md"],
            "skills": ["hivetask-rpi-lite", "copy-review"]
        })
    );
    let feature = confirmed["result"]["issue_id"].as_str().unwrap();
    a.sql(&source, &format!(
        "INSERT INTO task_schemas VALUES ('{feature}', '{schema}');
         CALL DOLT_COMMIT('-am', 'Explicit fixture selection', '--author', 'Fixture <fixture@example.invalid>');"
    ));
    let b = Device::new("task-destination");
    let snapshot = a.fixture.0.join("backup-v3");
    let destination = b.fixture.0.join("inactive");
    let manifest = &backup(&a, &source, &snapshot)["data"]["manifest"];
    assert_eq!(manifest["storage_schema_version"], 3);
    let restored = &restore(&b, &snapshot, &destination)["data"];
    assert_eq!(restored["active_root"], "inactive");
    assert_eq!(restored["workspace_id"], workspace);
    assert_eq!(restored["storage_schema_version"], 3);
    assert_eq!(restored["db_commit"], manifest["dolt_commit"]);
    assert_eq!(restored["asset_commit"], manifest["asset_git_commit"]);
    let status = b.hive(
        &b.repo,
        &["workspace", "status", "--workspace", path(&destination)],
        0,
    );
    assert_eq!(status["data"]["active_root"], "unregistered");
    assert_eq!(retained_rows(&b, &destination), retained);
    let schemas = || {
        b.sql(
            &destination,
            "SELECT issue_id, schema_json FROM task_schemas",
        )
    };
    let expected = json!([{"issue_id": feature, "schema_json": schema.to_string()}]);
    assert_eq!(schemas()["rows"], expected);

    // A stays stopped while B uses its own synthetic registration and local state.
    register_device_fixture(&b, &destination, &workspace);
    with_running(&b, &destination, |_| {
        assert_eq!(show(&b, &destination, "#7"), before);
        assert_eq!(show(&b, &destination, "#10")["issue"]["id"], feature);
        let write = |args: &[&str]| Request::preview(&b, &destination, args).confirm(&b);
        let revision = before["issue"]["revision"].as_str().unwrap();
        let changed = write(&[
            "issue",
            "update",
            ISSUE,
            "--area",
            AREA,
            "--if-match",
            &format!("{ISSUE}={revision}"),
            "--title",
            "Continue without a schema",
        ]);
        let updated = show(&b, &destination, "#7");
        assert_eq!(updated["issue"]["title"], "Continue without a schema");
        assert_eq!(
            updated["issue"]["revision"],
            changed["result"]["issue_revision"]
        );
        assert_ne!(updated["issue"]["revision"], revision);
        let next = write(&[
            "issue",
            "create",
            "--area",
            AREA,
            "--type",
            "bug",
            "--title",
            "Next work",
        ]);
        assert_eq!(next["result"]["number"], 42);
        assert_eq!(
            show(&b, &destination, "#42")["issue"]["id"],
            next["result"]["issue_id"]
        );
    });
    assert_eq!(schemas()["rows"], expected);

    // The JSON shape passes SQL, but a saved definition must include a Skill.
    let mut invalid = schema.clone();
    invalid["skills"] = json!([]);
    b.sql(&destination, &format!(
        "UPDATE task_schemas SET schema_json = '{invalid}' WHERE issue_id = '{feature}';
         CALL DOLT_COMMIT('-am', 'Invalid fixture selection', '--author', 'Fixture <fixture@example.invalid>');"
    ));
    let damaged = b.fixture.0.join("invalid-backup");
    backup(&b, &destination, &damaged);
    let target = a.fixture.0.join("rejected");
    let rejected = a.error(
        &a.repo,
        &[
            "backup",
            "restore",
            "--source",
            path(&damaged),
            "--target",
            path(&target),
        ],
        4,
        "CONSTRAINT_VIOLATION",
    );
    let diagnostic = &rejected["error"]["details"]["diagnostics"][0];
    assert_eq!(diagnostic["code"], "INVALID_TASK_SCHEMA");
    assert_eq!(diagnostic["record_ids"], json!([feature]));
    assert!(!target.exists());
}
