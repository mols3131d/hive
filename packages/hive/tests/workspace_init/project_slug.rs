use super::*;

const SECOND_PROJECT: &str = "01900000-0000-7000-8000-000000000018";
const PROJECT_NAME: &str = "Synthetic documentation";
const PROJECT_SLUG: &str = "user-guide-documentation";
const LEGACY_REQUEST: &str = "01900000-0000-4000-8000-000000000021";
const ASSIGN_REQUEST: &str = "01900000-0000-4000-8000-000000000022";
const COLLISION_REQUEST: &str = "01900000-0000-4000-8000-000000000023";
const ACTOR: &str = "fixture-planner";

#[test]
#[ignore = "requires pinned Dolt, the installed Hive CLI, and isolated Linux runtimes"]
fn project_slug_retains_v1_history_and_resolves_across_registered_devices() {
    let a = Device::new("project-slug-a");
    let b = Device::new("project-slug-b");
    let source = a.fixture.dir("source-data");
    let workspace = init_v1(&a, &source);
    a.sql(
        &source,
        &format!(
            "INSERT INTO areas (id, slug, name, revision)
                VALUES ('{AREA}', 'dogfooding', 'Synthetic Area', '{REV}');
             INSERT INTO projects (id, name, description, status, revision) VALUES
                ('{PROJECT}', '{PROJECT_NAME}', 'Preserved text', 'active', '{REV}'),
                ('{SECOND_PROJECT}', '{PROJECT_NAME}', NULL, 'completed', '{REV}');
             INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at)
                VALUES ('{ISSUE}', 1, '{AREA}', 'Synthetic issue', 'task', 'todo', 'Preserved criteria', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
             INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}');
             UPDATE workspace_counters SET next_value = 2 WHERE name = 'issue_number';
             CALL DOLT_COMMIT('-am', 'Seed v1 Project records', '--author', 'Synthetic <fixture@example.invalid>');"
        ),
    );

    let legacy_args = ["project", "create", "--name", "Synthetic v1 receipt"];
    let legacy_evidence = decision(
        &a,
        &workspace,
        LEGACY_REQUEST,
        json!([
            1,
            "project.create",
            workspace,
            ACTOR,
            "Synthetic v1 receipt"
        ]),
        None,
    );
    let legacy = with_running(&a, &source, |_| {
        fail(&a, &a.repo, &migration(&source), "AUTHORITY_UNVERIFIED");
        assert_eq!(
            a.hive(
                &a.repo,
                &["project", "show", PROJECT, "--workspace", path(&source)],
                0
            )["data"]["project"]["id"],
            PROJECT,
        );
        write(
            &a,
            &source,
            &legacy_args,
            LEGACY_REQUEST,
            &legacy_evidence,
            0,
        )
    });
    assert_eq!(legacy["data"]["outcome"], "confirmed");
    let legacy_id = legacy["data"]["result"]["project_id"].as_str().unwrap();
    let legacy_scope = json!({"project_id": legacy_id, "area_id": null, "task_id": null});
    assert_eq!(legacy["context"]["scope"], legacy_scope);

    let v1_dump = a.fixture.0.join("backup-v1");
    let v1_restore = b.fixture.0.join("restored-v1");
    assert_eq!(
        backup(&a, &source, &v1_dump)["data"]["manifest"]["storage_schema_version"],
        1,
    );
    assert_eq!(
        restore(&b, &v1_dump, &v1_restore)["data"]["storage_schema_version"],
        1,
    );
    let migrated = a.hive(&a.repo, &migration(&source), 0);
    assert_eq!(migrated["data"]["storage_schema_version"], 2);
    assert_eq!(
        a.hive(&a.repo, &migration(&source), 0)["data"]["outcome"],
        "already-current"
    );

    let assigned = decision(
        &a,
        &workspace,
        ASSIGN_REQUEST,
        json!([
            1,
            "project.set-slug",
            workspace,
            ACTOR,
            PROJECT,
            REV,
            PROJECT_SLUG
        ]),
        Some((PROJECT, REV, PROJECT_SLUG)),
    );
    let colliding = decision(
        &a,
        &workspace,
        COLLISION_REQUEST,
        json!([
            1,
            "project.set-slug",
            workspace,
            ACTOR,
            SECOND_PROJECT,
            REV,
            PROJECT_SLUG
        ]),
        Some((SECOND_PROJECT, REV, PROJECT_SLUG)),
    );
    let assign_args = [
        "project",
        "set-slug",
        PROJECT,
        "--slug",
        PROJECT_SLUG,
        "--if-match",
        REV,
    ];
    let conflict_args = [
        "project",
        "set-slug",
        SECOND_PROJECT,
        "--slug",
        PROJECT_SLUG,
        "--if-match",
        REV,
    ];
    let source_root = a.worktree("slug-root-a");
    let source_binding = a.bindings(&source, &workspace, "fixture-a", "old-alias");
    write_binding(&source_binding, &source, &workspace, "fixture-a", None);
    let (selected, assignment) = with_running(&a, &source, |port| {
        let legacy_replay = write(
            &a,
            &source,
            &legacy_args,
            LEGACY_REQUEST,
            &legacy_evidence,
            0,
        );
        assert_eq!(legacy_replay["data"]["outcome"], "replayed");
        assert_eq!(legacy_replay["context"]["scope"], legacy_scope);
        assert_eq!(legacy_replay["data"]["result"], legacy["data"]["result"]);
        assert_eq!(
            legacy_replay["data"]["confirmed_commit"],
            legacy["data"]["confirmed_commit"]
        );
        fail_write(
            &a,
            &source,
            &assign_args,
            ASSIGN_REQUEST,
            &colliding,
            "AUTHORITY_UNVERIFIED",
        );

        // An agent needs a reviewed decision for this exact assignment.
        let agent_assignment = [&["--agent"][..], &assign_args].concat();
        fail_write(
            &a,
            &source,
            &agent_assignment,
            ASSIGN_REQUEST,
            &colliding,
            "AUTHORITY_UNVERIFIED",
        );
        let unreviewed = [
            agent_assignment.as_slice(),
            &[
                "--workspace",
                path(&source),
                "--request-id",
                ASSIGN_REQUEST,
                "--actor",
                ACTOR,
            ],
        ]
        .concat();
        fail(&a, &a.repo, &unreviewed, "INVALID_ARGUMENT");

        let stale_revision = "01900000-0000-7000-8000-000000000088";
        let stale_request = "01900000-0000-4000-8000-000000000089";
        let stale = decision(
            &a,
            &workspace,
            stale_request,
            json!([
                1,
                "project.set-slug",
                workspace,
                ACTOR,
                PROJECT,
                stale_revision,
                PROJECT_SLUG
            ]),
            Some((PROJECT, stale_revision, PROJECT_SLUG)),
        );
        let stale_args = [
            "project",
            "set-slug",
            PROJECT,
            "--slug",
            PROJECT_SLUG,
            "--if-match",
            stale_revision,
        ];
        fail_write(
            &a,
            &source,
            &stale_args,
            stale_request,
            &stale,
            "STALE_REVISION",
        );
        let written = write(&a, &source, &agent_assignment, ASSIGN_REQUEST, &assigned, 0);
        let assigned_scope = json!({"project_id": PROJECT, "area_id": null, "task_id": null});
        assert_eq!(written["data"]["outcome"], "confirmed");
        assert_eq!(written["context"]["scope"], assigned_scope);
        assert_eq!(written["data"]["result"]["project_id"], PROJECT);
        assert_eq!(written["data"]["result"]["slug"], PROJECT_SLUG);
        assert_ne!(written["data"]["result"]["project_revision"], REV);
        let replay = write(&a, &source, &assign_args, ASSIGN_REQUEST, &assigned, 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        assert_eq!(replay["context"]["scope"], assigned_scope);
        assert_eq!(replay["data"]["result"], written["data"]["result"]);
        fail_write(
            &a,
            &source,
            &conflict_args,
            COLLISION_REQUEST,
            &colliding,
            "ALREADY_EXISTS",
        );

        let setup =
            |root: &Path, alias: &str, slug: &str| a.hive(root, &setup_args(alias, slug), 0);
        let selected = setup(&source_root, "fixture-a", PROJECT_SLUG);
        assert_eq!(selected["data"]["project_id"], PROJECT);
        let shown = verified_work_root_report(&a, &source_root, &workspace, port);
        assert_eq!(
            shown["data"]["dolt_commit"],
            selected["data"]["dolt_commit"]
        );
        assert_eq!(
            selected["data"]["dolt_commit"],
            written["data"]["confirmed_commit"]
        );
        for report in [&selected, &shown] {
            assert_project_selection(report, json!(PROJECT_SLUG));
        }

        let show = a.hive(&source_root, &["project", "show"], 0);
        assert_eq!(show["data"]["project"]["description"], "Preserved text");
        assert_eq!(show["data"]["project"]["slug"], PROJECT_SLUG);
        assert_eq!(show["data"]["tasks"]["items"], json!([ISSUE]));
        assert_eq!(
            a.hive(&source_root, &["project", "list"], 0)["data"]["items"][1]["slug"],
            Value::Null,
        );

        let invalid = a.worktree("invalid-slug");
        let config_tree = tree(&a.fixture.0.join("config"));
        let missing = a.error(
            &invalid,
            &setup_args("fixture-a", "missing-project"),
            3,
            "NOT_FOUND",
        );
        assert_eq!(
            missing["error"]["input"],
            json!({"kind": "project", "source": "cli"})
        );
        fail(
            &a,
            &invalid,
            &setup_args("fixture-a", "../invalid"),
            "INVALID_ARGUMENT",
        );
        assert_eq!(tree(&a.fixture.0.join("config")), config_tree);
        write_binding(
            &source_binding,
            &source,
            &workspace,
            "fixture-a",
            Some((PROJECT_SLUG, SECOND_PROJECT)),
        );
        let alias_conflict = a.worktree("alias-conflict");
        let config_tree = tree(&a.fixture.0.join("config"));
        fail(
            &a,
            &alias_conflict,
            &setup_args("fixture-a", PROJECT_SLUG),
            "AMBIGUOUS_SCOPE",
        );
        assert_eq!(tree(&a.fixture.0.join("config")), config_tree);
        assert_eq!(
            setup(&alias_conflict, "fixture-a", PROJECT)["data"]["project_id"],
            PROJECT
        );

        write_binding(
            &source_binding,
            &source,
            &workspace,
            "fixture-a",
            Some((PROJECT_SLUG, PROJECT)),
        );
        assert_eq!(
            setup(&a.worktree("alias-agreement"), "fixture-a", PROJECT_SLUG)["data"]["project_id"],
            PROJECT,
        );
        write_binding(
            &source_binding,
            &source,
            &workspace,
            "fixture-a",
            Some(("legacy-kebab", SECOND_PROJECT)),
        );
        let alias_fallback = a.worktree("alias-fallback");
        let null_slug = setup(&alias_fallback, "fixture-a", "legacy-kebab");
        let shown = verified_work_root_report(&a, &alias_fallback, &workspace, port);
        assert_eq!(
            shown["data"]["dolt_commit"],
            null_slug["data"]["dolt_commit"]
        );
        for report in [&null_slug, &shown] {
            assert_eq!(report["data"]["project_id"], SECOND_PROJECT);
            assert_eq!(report["data"]["project_alias"], "legacy-kebab");
            assert_project_selection(report, Value::Null);
        }
        let offline = a.hive(
            &alias_fallback,
            &["config", "show", "--scope", "work-root"],
            0,
        );
        for key in ["project_name", "project_slug"] {
            assert!(offline["data"].get(key).is_none(), "{offline}");
            assert!(offline["data"]["sources"].get(key).is_none(), "{offline}");
        }
        write_binding(&source_binding, &source, &workspace, "fixture-a", None);

        let prior_project = &legacy["data"]["result"];
        race_slug_assignments(
            &a,
            &source,
            &workspace,
            prior_project["project_id"].as_str().unwrap(),
            prior_project["project_revision"].as_str().unwrap(),
        );

        let export = a.fixture.0.join("shared-scope.json");
        a.hive(
            &source_root,
            &["config", "export", "--destination", path(&export)],
            0,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(export).unwrap()).unwrap(),
            json!({"version":1, "workspace_id":workspace, "area_id":AREA, "project_id":PROJECT}),
        );
        (selected, written)
    });

    let v2_dump = a.fixture.0.join("backup-v2");
    let destination = b.fixture.0.join("restored-data-b");
    let manifest = backup(&a, &source, &v2_dump)["data"]["manifest"].clone();
    assert_eq!(manifest["storage_schema_version"], 2);
    let restored = restore(&b, &v2_dump, &destination);
    assert_eq!(restored["data"]["storage_schema_version"], 2);
    assert_eq!(restored["data"]["db_commit"], manifest["dolt_commit"]);
    assert_eq!(restored["data"]["active_root"], "inactive");

    let b_root = b.worktree("slug-root-b");
    let b_binding = b.fixture.0.join("config/hive/scope-bindings.yml");
    write_binding(&b_binding, &destination, &workspace, "fixture-b", None);
    fail(
        &b,
        &b_root,
        &setup_args("fixture-b", PROJECT_SLUG),
        "AUTHORITY_UNVERIFIED",
    );
    fail(
        &b,
        &b.repo,
        &[
            "workspace",
            "start",
            "--workspace",
            path(&destination),
            "--dolt-bin",
            path(&b.dolt),
            "--port",
            "12345",
        ],
        "AUTHORITY_UNVERIFIED",
    );
    fail_write(
        &b,
        &destination,
        &conflict_args,
        COLLISION_REQUEST,
        &colliding,
        "AUTHORITY_UNVERIFIED",
    );
    assert!(!b.fixture.0.join("config/hive/work-roots").exists());
    assert_eq!(
        b.sql(&destination, "SELECT DOLT_HASHOF('HEAD') AS revision")["rows"][0]["revision"],
        manifest["dolt_commit"]
    );

    // This is a synthetic registration in a separate XDG state directory,
    // after A has stopped. It is not a product authority transfer.
    register_device_fixture(&b, &destination, &workspace);
    with_running(&b, &destination, |_| {
        let rebound = b.hive(&b_root, &setup_args("fixture-b", PROJECT_SLUG), 0);
        for field in ["workspace_id", "area_id", "project_id", "project_slug"] {
            assert_eq!(rebound["data"][field], selected["data"][field]);
        }
        assert_ne!(
            rebound["data"]["workspace_root"],
            selected["data"]["workspace_root"]
        );
        assert_ne!(rebound["data"]["work_root"], selected["data"]["work_root"]);
        let shown = b.hive(
            &b_root,
            &["config", "show", "--scope", "work-root", "--verify-runtime"],
            0,
        );
        assert_eq!(shown["data"]["project_slug"], PROJECT_SLUG);
        assert_eq!(shown["data"]["project_id"], PROJECT);
        assert_eq!(shown["data"]["project_name"], PROJECT_NAME);
    });

    b.hive(&b.repo, &task_storage::migration(&destination), 0);
    with_running(&b, &destination, |_| {
        let review = b.fixture.0.join("review.json");
        for (args, request, evidence, original) in [
            (&legacy_args[..], LEGACY_REQUEST, &legacy_evidence, &legacy),
            (&assign_args[..], ASSIGN_REQUEST, &assigned, &assignment),
        ] {
            fs::copy(evidence, &review).unwrap();
            let replay = write(&b, &destination, args, request, &review, 0);
            assert_eq!(replay["data"]["outcome"], "replayed");
            assert_eq!(replay["context"]["scope"], original["context"]["scope"]);
            for field in ["result", "confirmed_commit"] {
                assert_eq!(replay["data"][field], original["data"][field]);
            }
        }
        let shown = b.hive(&b_root, &["project", "show"], 0);
        assert_eq!(shown["data"]["project"]["slug"], PROJECT_SLUG);
        assert_eq!(shown["data"]["tasks"]["items"], json!([ISSUE]));
    });
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn project_slug_and_local_alias_must_agree_on_current_schema() {
    let device = Device::new("alias-conflict");
    let root = device.fixture.dir("workspace");
    let workspace = init(&device, &root);
    device.sql(
        &root,
        &format!(
            "INSERT INTO areas (id, slug, name, revision)
                VALUES ('{AREA}', 'dogfooding', 'Synthetic Area', '{REV}');
             INSERT INTO projects (id, slug, name, status, revision) VALUES
                ('{PROJECT}', '{PROJECT_SLUG}', '{PROJECT_NAME}', 'active', '{REV}'),
                ('{SECOND_PROJECT}', NULL, 'Other project', 'active', '{REV}');
             CALL DOLT_COMMIT('-am', 'Seed conflicting selection', '--author', 'Fixture <fixture@example.invalid>');"
        ),
    );
    let config = device.fixture.0.join("config/hive");
    write_binding(
        &config.join("scope-bindings.yml"),
        &root,
        &workspace,
        "trial",
        Some((PROJECT_SLUG, SECOND_PROJECT)),
    );
    with_running(&device, &root, |port| {
        let before = tree(&config);
        device.error(
            &device.repo,
            &setup_args("trial", PROJECT_SLUG),
            2,
            "AMBIGUOUS_SCOPE",
        );
        assert_eq!(tree(&config), before);
        assert!(!device.repo.join(".local").exists());

        let exact = device.hive(&device.repo, &setup_args("trial", PROJECT), 0);
        let shown = verified_work_root_report(&device, &device.repo, &workspace, port);
        for selection in [&exact, &shown] {
            assert_eq!(selection["data"]["project_id"], PROJECT);
            assert_project_selection(selection, json!(PROJECT_SLUG));
        }
    });
}

fn assert_project_selection(report: &Value, slug: Value) {
    assert_eq!(report["data"]["project_name"], PROJECT_NAME);
    assert_eq!(report["data"].get("project_slug"), Some(&slug), "{report}");
    for key in ["project_name", "project_slug"] {
        assert_eq!(report["data"]["sources"][key], "dolt-commit");
    }
}

#[test]
#[ignore = "requires pinned Dolt and process fault injection in isolated Linux workspaces"]
fn project_slug_migration_resumes_only_verified_interrupted_states() {
    for phase in ["ddl", "commit", "descriptor"] {
        let device = Device::new("isolated-migration");
        let root = device.fixture.dir("versioned-store");
        let workspace = init_v1(&device, &root);
        let base =
            device.sql(&root, "SELECT DOLT_HASHOF('HEAD') AS revision")["rows"][0]["revision"]
                .clone();
        interrupt_migration(
            &device,
            &root,
            phase,
            &migration(&root),
            "ALTER TABLE projects",
            2,
        );
        let state = device
            .fixture
            .0
            .join("state/hive/workspaces")
            .join(&workspace);
        let marker = state.join("project-slug-migration.json");
        assert!(marker.is_file(), "{phase}");
        assert_eq!(
            fs::read_to_string(root.join("hive-workspace.yml"))
                .unwrap()
                .contains("schema_version: 2"),
            phase == "descriptor",
        );
        let revision =
            device.sql(&root, "SELECT DOLT_HASHOF('HEAD') AS revision")["rows"][0]["revision"]
                .clone();
        assert_eq!(revision == base, phase == "ddl");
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

        if phase == "ddl" {
            // The migration must never commit an unrelated change to the
            // very same table, even with the expected DDL already present.
            let preserve = fs::read(&marker).unwrap();
            device.sql(
                &root,
                &format!(
                    "INSERT INTO projects (id, name, status, revision)
                 VALUES ('{PROJECT}', 'Unrelated fixture edit', 'active', '{REV}');"
                ),
            );
            let dirty = device.sql(&root, "SELECT DOLT_HASHOF_DB('WORKING') AS root");
            fail(
                &device,
                &device.repo,
                &migration(&root),
                "AUTHORITY_UNVERIFIED",
            );
            assert_eq!(fs::read(&marker).unwrap(), preserve);
            assert_eq!(
                device.sql(&root, "SELECT DOLT_HASHOF_DB('WORKING') AS root"),
                dirty
            );
            // Remove only the synthetic edit that this test just introduced.
            device.sql(
                &root,
                &format!("DELETE FROM projects WHERE id = '{PROJECT}';"),
            );
        }
        let resumed = device.hive(&device.repo, &migration(&root), 0);
        assert_eq!(resumed["data"]["outcome"], "migrated");
        assert_eq!(resumed["data"]["storage_schema_version"], 2);
        assert!(!marker.exists());
        let after =
            device.sql(&root, "SELECT DOLT_HASHOF('HEAD') AS revision")["rows"][0]["revision"]
                .clone();
        let parent = device.sql(
            &root,
            "SELECT parent_hash FROM dolt_commit_ancestors WHERE commit_hash = DOLT_HASHOF('HEAD')",
        );
        assert_eq!(parent["rows"], json!([{"parent_hash": base}]));
        assert_eq!(
            device.hive(&device.repo, &migration(&root), 0)["data"]["dolt_commit"],
            after
        );

        if phase != "ddl" {
            assert_eq!(after, revision);
        }
    }
}

pub(super) fn interrupt_migration(
    device: &Device,
    root: &Path,
    phase: &str,
    migration: &[&str],
    ddl: &str,
    version: u32,
) {
    let wrapped = device.fixture.0.join("bin/dolt");
    fs::remove_file(&wrapped).unwrap();
    let real = shell_word(path(&device.dolt));
    let descriptor = shell_word(path(&root.join("hive-workspace.yml")));
    let ddl = shell_word(ddl);
    fs::write(
        &wrapped,
        format!(
            r#"#!/bin/sh
{real} "$@" || exit "$?"
case {phase} in
  ddl) case "$*" in *{ddl}*) exit 71;; esac;;
  add) if [ "$1" = add ]; then exit 74; fi;;
  commit) if [ "$1" = commit ]; then exit 72; fi;;
  descriptor) if [ "$1" = sql ] && /usr/bin/grep -q '^schema_version: {version}$' {descriptor}; then exit 73; fi;;
esac
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapped, fs::Permissions::from_mode(0o700)).unwrap();
    let interrupted = device
        .command(&device.binary, &device.repo)
        .arg("--json")
        .args(migration)
        .output()
        .unwrap();
    fs::remove_file(&wrapped).unwrap();
    symlink(&device.dolt, &wrapped).unwrap();
    assert!(!interrupted.status.success(), "{phase}: {interrupted:?}");
}

fn race_slug_assignments(
    device: &Device,
    root: &Path,
    workspace: &str,
    old_project: &str,
    old_revision: &str,
) {
    let slug = "contended-project-slug";
    let attempts = [
        (SECOND_PROJECT, REV, "01900000-0000-4000-8000-000000000024"),
        (
            old_project,
            old_revision,
            "01900000-0000-4000-8000-000000000025",
        ),
    ]
    .map(|(project, revision, request)| {
        let approval = decision(
            device,
            workspace,
            request,
            json!([
                1,
                "project.set-slug",
                workspace,
                ACTOR,
                project,
                revision,
                slug
            ]),
            Some((project, revision, slug)),
        );
        let command = [
            "project",
            "set-slug",
            project,
            "--slug",
            slug,
            "--if-match",
            revision,
        ];
        (command, request, approval)
    });
    let children = attempts.each_ref().map(|(command, request, approval)| {
        device
            .command(&device.binary, &device.repo)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .arg("--json")
            .args(write_args(root, command, request, approval))
            .spawn()
            .unwrap()
    });
    let results = children.map(|child| child.wait_with_output().unwrap());
    assert_eq!(
        results
            .iter()
            .filter(|result| result.status.success())
            .count(),
        1,
        "{results:?}"
    );
    for (result, (command, request, approval)) in results.into_iter().zip(attempts) {
        if !result.status.success() {
            let failure: Value = serde_json::from_slice(&result.stdout).unwrap();
            if failure["error"]["code"] == "LOCK_BUSY" {
                fail_write(device, root, &command, request, &approval, "ALREADY_EXISTS");
            } else {
                assert_eq!(failure["error"]["code"], "ALREADY_EXISTS", "{failure}");
            }
        }
    }
}

pub(super) fn init(device: &Device, root: &Path) -> String {
    let init = device.hive(
        &device.repo,
        &[
            "workspace",
            "init",
            "--register-runtime",
            "--target",
            path(root),
        ],
        0,
    );
    init["data"]["workspace_id"].as_str().unwrap().to_owned()
}

pub(super) fn init_v1(device: &Device, root: &Path) -> String {
    const INITIAL: &str = include_str!("../../assets/schema/dolt/0001_initial.sql");
    let workspace = init(device, root);
    // Keep the synthetic registration and assets, but start a separate history
    // whose first workspace commit contains only the pinned 0001 schema.
    let db = root.join("db");
    fs::rename(
        db.join(".dolt"),
        device.fixture.0.join(format!("bootstrap-{workspace}")),
    )
    .unwrap();
    checked(device.command(&device.dolt, &db).args([
        "init",
        "--initial-branch",
        "main",
        "--name",
        "Hive",
        "--email",
        "bootstrap@hive.invalid",
    ]));
    let digest = format!("{:x}", Sha256::digest(INITIAL));
    device.sql(
        root,
        &format!(
            "{INITIAL}
             INSERT INTO workspace_meta VALUES (1, '{workspace}');
             INSERT INTO schema_migrations VALUES (1, '{digest}', UTC_TIMESTAMP(6));
             INSERT INTO workspace_counters VALUES ('issue_number', 1);
             CALL DOLT_COMMIT('-Am', 'Initialize Hive workspace', '--author', 'Hive <bootstrap@hive.invalid>');"
        ),
    );
    // Match bootstrap's private storage lock before any offline maintenance.
    fs::set_permissions(
        db.join(".dolt/noms/LOCK"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let marker = root.join("hive-workspace.yml");
    let descriptor = fs::read_to_string(&marker).unwrap();
    fs::write(
        marker,
        descriptor.replace("schema_version: 4", "schema_version: 1"),
    )
    .unwrap();
    workspace
}

pub(super) fn migration(root: &Path) -> [&str; 4] {
    [
        "workspace",
        "migrate-project-slugs",
        "--workspace",
        path(root),
    ]
}

pub(super) fn backup(device: &Device, root: &Path, target: &Path) -> Value {
    device.hive(
        &device.repo,
        &[
            "backup",
            "create",
            "--workspace",
            path(root),
            "--destination",
            path(target),
        ],
        0,
    )
}

pub(super) fn restore(device: &Device, snapshot: &Path, target: &Path) -> Value {
    device.hive(
        &device.repo,
        &[
            "backup",
            "restore",
            "--source",
            path(snapshot),
            "--target",
            path(target),
        ],
        0,
    )
}

pub(super) fn with_running<T>(device: &Device, root: &Path, test: impl FnOnce(&str) -> T) -> T {
    with_launch(device, root, |port, _| test(port))
}

pub(super) fn with_launch<T>(
    device: &Device,
    root: &Path,
    test: impl FnOnce(&str, &Value) -> T,
) -> T {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let launch = device.hive(
        &device.repo,
        &[
            "workspace",
            "start",
            "--workspace",
            path(root),
            "--dolt-bin",
            path(&device.dolt),
            "--port",
            &port,
        ],
        0,
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        test(&port, &launch["data"])
    }));
    device.hive(
        &device.repo,
        &["workspace", "stop", "--workspace", path(root)],
        0,
    );
    result.unwrap_or_else(|error| std::panic::resume_unwind(error))
}

fn decision(
    device: &Device,
    workspace: &str,
    request: &str,
    fingerprint: Value,
    assignment: Option<(&str, &str, &str)>,
) -> PathBuf {
    let mut evidence = json!({
        "version": 1, "operation": fingerprint[1], "workspace_id": workspace, "request_id": request,
        "actor_ref": ACTOR, "membership": null, "fingerprint": format!("{:x}", Sha256::digest(fingerprint.to_string())),
        "authorization_ref": "fixture-auth", "evidence_id": "fixture-evidence", "revision": "r1",
        "source_ref": "fixture-source", "issuer_ref": "fixture-issuer", "withdrawn": false,
        "valid_from": "2000-01-01T00:00:00Z", "expires_at": "2099-01-01T00:00:00Z",
    });
    if let Some((project_id, revision, slug)) = assignment {
        evidence["slug_assignment"] = json!({
            "project_id": project_id, "expected_project_revision": revision, "slug": slug,
        });
    }
    let file = device.fixture.0.join(format!("decision-{request}.json"));
    fs::write(
        &file,
        json!({"decision": "allow", "evidence": evidence}).to_string(),
    )
    .unwrap();
    file
}

fn write(
    device: &Device,
    root: &Path,
    command: &[&str],
    request: &str,
    evidence: &Path,
    status: i32,
) -> Value {
    device.hive(
        &device.repo,
        &write_args(root, command, request, evidence),
        status,
    )
}

fn fail_write(
    device: &Device,
    root: &Path,
    command: &[&str],
    request: &str,
    evidence: &Path,
    expected: &str,
) {
    fail(
        device,
        &device.repo,
        &write_args(root, command, request, evidence),
        expected,
    );
}

fn write_args<'a>(
    root: &'a Path,
    command: &[&'a str],
    request: &'a str,
    evidence: &'a Path,
) -> Vec<&'a str> {
    [
        command,
        &[
            "--workspace",
            path(root),
            "--request-id",
            request,
            "--actor",
            ACTOR,
            "--evidence-file",
            path(evidence),
        ],
    ]
    .concat()
}

pub(super) fn fail(device: &Device, cwd: &Path, args: &[&str], expected: &str) {
    let output = device
        .command(&device.binary, cwd)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{args:?}: {output:?}");
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
    assert_eq!(reply["error"]["code"], expected, "{args:?}: {reply}");
}

fn setup_args<'a>(alias: &'a str, selector: &'a str) -> [&'a str; 8] {
    [
        "config",
        "setup",
        "--workspace-slug",
        alias,
        "--area",
        "dogfooding",
        "--project",
        selector,
    ]
}

fn write_binding(
    file: &Path,
    root: &Path,
    workspace: &str,
    alias: &str,
    legacy: Option<(&str, &str)>,
) {
    let mut binding = json!({"alias": alias, "workspace_id": workspace, "root": root});
    if let Some((token, project)) = legacy {
        binding["projects"] = json!({token: project});
    }
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        file,
        json!({"version": 1, "workspaces": [binding]}).to_string(),
    )
    .unwrap();
}

pub(super) fn register_device_fixture(device: &Device, root: &Path, workspace: &str) {
    let state = device
        .fixture
        .0
        .join("state/hive/workspaces")
        .join(workspace);
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    fs::write(state.join("lock"), b"").unwrap();
    fs::set_permissions(state.join("lock"), fs::Permissions::from_mode(0o600)).unwrap();
    let registration = state.join("active-root.json");
    fs::write(
        &registration,
        json!({
            "version": 2, "workspace_id": workspace, "workspace_root": root,
        })
        .to_string(),
    )
    .unwrap();
    fs::set_permissions(registration, fs::Permissions::from_mode(0o600)).unwrap();
}

fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
