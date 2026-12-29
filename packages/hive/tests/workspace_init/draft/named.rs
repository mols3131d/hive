//! Named Markdown uses the same draft, review and revision checks as other Issue links.
use super::*;

const SECOND: &str = "01900000-0000-7000-8000-000000000010";
const UNASSIGNED: &str = "01900000-0000-7000-8000-000000000011";

fn tasks(d: &Device, root: &Path) -> String {
    let workspace = seed(d, root);
    // Select a non-alphabetical definition in the stopped synthetic workspace.
    let schema = json!({"name":"audit","artifacts":["review.md","plan.md"],"skills":["audit"]});
    d.sql(root, &format!(
        "INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at) VALUES
            ('{SECOND}',2,'{AREA}','Second','task','todo','Checked','{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
            ('{UNASSIGNED}',3,'{AREA}','Unassigned','task','todo','Checked','{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE workspace_counters SET next_value = 4 WHERE name = 'issue_number';
         INSERT INTO task_schemas VALUES ('{ISSUE}', '{schema}'), ('{SECOND}', '{schema}');
         CALL DOLT_COMMIT('-am','Select synthetic schemas','--author','Synthetic <fixture@example.invalid>');"
    ));
    workspace
}

fn named(d: &Device, task: &str, name: &str, body: &str) -> File {
    let scope = format!("task:{task}");
    let file = File::open(
        d,
        &d.repo,
        &[
            "new", "artifact", "--title", "Report", "--scope", &scope, "--name", name,
        ],
    );
    file.edit(
        |h| {
            assert_eq!(h["version"], 2);
            assert_eq!(h["record"], "artifact");
            assert_eq!(h["link"]["type"], "task");
            assert_eq!(h["link"]["name"], name);
            assert!(h.get("schema").is_none());
        },
        body,
    );
    file
}

fn approve(d: &Device, file: &File, operation: &str) -> String {
    file.decision(d, &status(d, &d.repo, &[]), operation, "allow")
}

fn save(d: &Device, file: &File) -> Value {
    let decision = approve(d, file, "artifact.create-for-task");
    let saved = apply(d, &d.repo, &[], &[&decision], 0);
    assert_eq!(saved[0]["outcome"], "confirmed");
    saved[0].clone()
}

fn bound(name: &str, write: &Value) -> Value {
    let result = &write["result"];
    json!({"name":name,"state":"bound","artifact_id":result["artifact_id"],"revision":result["artifact_revision"]})
}

fn read(d: &Device, task: &str, write: &Value) -> Value {
    let result = &write["result"];
    let scope = format!("task:{task}");
    let id = text(&result["artifact_id"]);
    let show = d.hive(&d.repo, &["artifact", "show", id, "--scope", &scope], 0);
    let artifact = &show["data"]["artifact"];
    assert_eq!(artifact["revision"], result["artifact_revision"]);
    artifact["body"].clone()
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn names_belong_to_one_task_and_never_follow_titles() {
    let d = Device::new("two-plans");
    let cwd = &d.repo;
    let root = d.fixture.dir("workspace");
    let workspace = tasks(&d, &root);
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        assert!(issue(&d, cwd, UNASSIGNED).get("documents").is_none());
        for (task, name) in [
            (UNASSIGNED, "plan.md"),
            (ISSUE, "Plan.md"),
            (ISSUE, "other.md"),
        ] {
            d.error(
                cwd,
                &[
                    "draft",
                    "new",
                    "artifact",
                    "--title",
                    "Report",
                    "--scope",
                    &format!("task:{task}"),
                    "--name",
                    name,
                ],
                2,
                "INVALID_ARGUMENT",
            );
        }
        let scope = format!("task:{ISSUE}");
        let ordinary = File::open(
            &d,
            cwd,
            &["new", "artifact", "--title", "plan.md", "--scope", &scope],
        );
        ordinary.edit(|_| {}, "Ordinary link");
        let linked = save(&d, &ordinary);
        let review = json!({"name":"review.md","state":"unwritten"});
        assert_eq!(
            issue(&d, cwd, ISSUE)["documents"],
            json!([review, {"name":"plan.md","state":"unwritten"}])
        );

        let first = save(&d, &named(&d, ISSUE, "plan.md", "# Compare totals\n"));
        let second = save(&d, &named(&d, SECOND, "plan.md", "# Check units\n"));
        assert_ne!(
            first["result"]["artifact_id"],
            second["result"]["artifact_id"]
        );
        assert_ne!(
            first["result"]["artifact_id"],
            linked["result"]["artifact_id"]
        );
        for (task, write, body) in [
            (ISSUE, &first, "# Compare totals\n"),
            (SECOND, &second, "# Check units\n"),
        ] {
            let shown = issue(&d, cwd, task);
            assert_eq!(shown["documents"], json!([review, bound("plan.md", write)]));
            assert_eq!(shown["status"], "todo");
            assert_eq!(shown["revision"], write["result"]["target_revision"]);
            assert_eq!(read(&d, task, write), body);
        }
        assert_eq!(read(&d, ISSUE, &linked), "Ordinary link");
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn competing_first_writes_bind_once_and_recheck_current_scope() {
    let d = Device::new("one-binding");
    let cwd = &d.repo;
    let root = d.fixture.dir("workspace");
    let workspace = tasks(&d, &root);
    let scope = format!("task:{ISSUE}");
    let (id, edit) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let first = named(&d, ISSUE, "plan.md", "First");
        let other = named(&d, ISSUE, "plan.md", "Competing");
        let review = status(&d, cwd, &[]);
        let items =
            [&first, &other].map(|f| f.decision(&d, &review, "artifact.create-for-task", "allow"));
        // Both pass preflight against one revision, then take the writer lock separately.
        let batch = apply(&d, cwd, &[], &[&items[0], &items[1]], 5);
        assert_eq!(batch[0]["outcome"], "confirmed");
        assert_eq!(batch[1]["error"]["code"], "REQUEST_CONFLICT");
        let retry = apply(&d, cwd, &[], &[&items[0]], 0);
        assert_eq!(retry[0]["outcome"], "replayed");
        assert_eq!(retry[0]["confirmed_commit"], batch[0]["confirmed_commit"]);
        assert_eq!(retry[0]["result"], batch[0]["result"]);
        d.error(
            cwd,
            &[
                "draft", "new", "artifact", "--title", "Again", "--scope", &scope, "--name",
                "plan.md",
            ],
            5,
            "REQUEST_CONFLICT",
        );
        assert_eq!(read(&d, ISSUE, &batch[0]), "First");
        let id = text(&batch[0]["result"]["artifact_id"]);
        let edit = File::open(&d, cwd, &["edit", "artifact", id, "--scope", &scope]);
        edit.edit(|_| {}, "Must not be written");
        (
            id.to_owned(),
            approve(&d, &edit, "artifact.update-for-task"),
        )
    });

    // The approved edit now covers only one of two direct links.
    d.sql(&root, &format!(
        "INSERT INTO artifact_areas VALUES ('{id}','{OTHER_AREA}');
         CALL DOLT_COMMIT('-am','Share across Areas','--author','Synthetic <fixture@example.invalid>');"
    ));
    let state = || {
        d.sql(&root, "SELECT DOLT_HASHOF('HEAD') AS head,
        DOLT_HASHOF_DB('STAGED') AS staged, DOLT_HASHOF_DB('WORKING') AS working,
        (SELECT COUNT(*) FROM artifacts) AS artifacts, (SELECT COUNT(*) FROM artifact_issues) AS links,
        (SELECT COUNT(*) FROM operation_receipts) AS receipts, (SELECT COUNT(*) FROM task_artifacts) AS bindings")
    };
    let before = state();
    for key in ["artifacts", "links", "receipts", "bindings"] {
        assert_eq!(before["rows"][0][key], 1, "{before}");
    }
    with_running(&d, &root, |_| {
        assert_eq!(
            issue(&d, cwd, ISSUE)["documents"][1],
            json!({"name":"plan.md","state":"restricted"})
        );
        d.error(
            cwd,
            &["artifact", "show", &id, "--scope", &scope],
            6,
            "UNAUTHORIZED",
        );
        assert_eq!(
            apply(&d, cwd, &[], &[&edit], 7)[0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
    });
    assert_eq!(state(), before);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn review_revises_the_same_plan_and_preserves_the_original_commit() {
    let d = Device::new("review-plan");
    let root = d.fixture.dir("workspace");
    let workspace = tasks(&d, &root);
    let cwd = &d.repo;
    let scope = format!("task:{ISSUE}");
    let (first, finding) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let plan = named(&d, ISSUE, "plan.md", "# Compare by batch");
        let request = plan.request.as_str();
        let first = apply(&d, cwd, AGENT, &[request], 0)[0].clone();
        let finding = save(
            &d,
            &named(&d, ISSUE, "review.md", "# A retry duplicates notes"),
        );
        (first, finding)
    });
    let id = text(&first["result"]["artifact_id"]);
    with_running(&d, &root, |_| {
        let edit = |body: &str| {
            let f = File::open(&d, cwd, &["edit", "artifact", id, "--scope", &scope]);
            f.edit(|_| {}, body);
            approve(&d, &f, "artifact.update-for-task")
        };
        let update = edit("# Compare by source ID across retries");
        let stale = edit("Obsolete change");
        let saved = &apply(&d, cwd, &[], &[&update], 0)[0];
        assert_eq!(saved["result"]["artifact_id"], id);
        assert_ne!(
            saved["result"]["artifact_revision"],
            first["result"]["artifact_revision"]
        );
        let before = d.hive(cwd, &["task", "show", ISSUE], 0);
        assert_eq!(
            apply(&d, cwd, &[], &[&stale], 5)[0]["error"]["code"],
            "STALE_REVISION"
        );
        assert_eq!(before, d.hive(cwd, &["task", "show", ISSUE], 0));
        assert_eq!(
            before["data"]["task"]["documents"],
            json!([bound("review.md", &finding), bound("plan.md", saved)])
        );
        assert_eq!(
            read(&d, ISSUE, saved),
            "# Compare by source ID across retries"
        );
        assert_eq!(read(&d, ISSUE, &finding), "# A retry duplicates notes");
    });
    let commit = text(&first["confirmed_commit"]);
    let original = d.sql(
        &root,
        &format!("SELECT body, revision FROM artifacts AS OF '{commit}' WHERE id = '{id}'"),
    );
    assert_eq!(original["rows"][0]["body"], "# Compare by batch");
    assert_eq!(
        original["rows"][0]["revision"],
        first["result"]["artifact_revision"]
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn named_backup_retains_bindings_and_invalid_positions_fail_closed() {
    let d = Device::new("named-backup");
    let root = d.fixture.dir("workspace");
    let workspace = tasks(&d, &root);
    let plan = with_running(&d, &root, |port| {
        connect(&d, &d.repo, &root, &workspace, port);
        let draft = named(&d, ISSUE, "plan.md", "Measure each unit");
        let approval = approve(&d, &draft, "artifact.create-for-task");
        draft.edit(
            |h| {
                h["link"]["name"] = json!("review.md");
                h["link"]["document_index"] = json!(0);
            },
            "Measure each unit",
        );
        assert_eq!(
            apply(&d, &d.repo, &[], &[&approval], 7)[0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        draft.edit(
            |h| {
                h["link"]["name"] = json!("plan.md");
                h["link"]["document_index"] = json!(1);
            },
            "Measure each unit",
        );
        apply(&d, &d.repo, &[], &[&approval], 0)[0].clone()
    });
    let snapshot = d.fixture.0.join("snapshot");
    let destination = d.fixture.0.join("inactive");
    project_slug::backup(&d, &root, &snapshot);
    project_slug::restore(&d, &snapshot, &destination);
    let rows = d.sql(
        &destination,
        "SELECT issue_id, document_index, artifact_id FROM task_artifacts",
    );
    assert_eq!(
        rows["rows"],
        json!([{"issue_id":ISSUE, "document_index":1, "artifact_id":plan["result"]["artifact_id"]}])
    );
    d.sql(&root, "UPDATE task_artifacts SET document_index=2;
        CALL DOLT_COMMIT('-am','Out of range fixture','--author','Fixture <fixture@example.invalid>');");
    with_running(&d, &root, |_| {
        d.error(&d.repo, &["task", "show", ISSUE], 4, "INVALID_RECORD");
        let checked = d.hive(&d.repo, &["validate", "--all"], 4);
        assert!(
            checked.to_string().contains("INVALID_TASK_DOCUMENT"),
            "{checked}"
        );
    });
}

#[path = "task_acceptance.rs"]
mod task_acceptance;
