//! Current approvals are checked independently, before historical proof.
use super::*;

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_current_scope_and_conflicts_survive_an_invalid_receipt_base() {
    let d = Device::new("invalid-base");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let alternate = d.fixture.0.join("alternate.json");
    let (issue, id, approved, next) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let issue = File::new_lite_task(&d, cwd, "Initial");
        issue.edit(|_| {}, "Other payload");
        let other = issue.decision(&d, &status(&d, cwd, AGENT), "task.create", "allow");
        fs::rename(other.split_once('=').unwrap().1, &alternate).unwrap();
        issue.edit(|_| {}, "Original payload");
        let approved = issue.decision(&d, &status(&d, cwd, AGENT), "task.create", "allow");
        let saved = apply(&d, cwd, AGENT, &[&approved], 0);
        let id = text(&saved[0]["result"]["task_id"]).to_owned();
        let fresh = File::open(&d, cwd, &["new", "artifact", "--title", "Independent"]);
        let next = fresh.decision(&d, &status(&d, cwd, AGENT), "artifact.create", "allow");
        (issue, id, approved, next)
    });
    d.sql(&root, &format!(
        "UPDATE operation_receipts SET base_commit = DOLT_HASHOF('HEAD') WHERE request_id = '{}';
         CALL DOLT_COMMIT('-am','Invalid receipt base','--author','Synthetic <fixture@example.invalid>');",
        issue.request
    ));
    with_running(&d, &root, |_| {
        let retry = apply(&d, cwd, AGENT, &[&approved, &next], 8);
        assert_eq!(retry[0]["outcome"], "uncertain");
        assert_eq!(retry[1]["outcome"], "not_attempted");
    });
    d.sql(&root, &format!(
        "DELETE FROM task_schemas WHERE issue_id = '{id}';
         DELETE FROM issues WHERE id = '{id}';
         CALL DOLT_COMMIT('-am','Remove the created Issue','--author','Synthetic <fixture@example.invalid>');"
    ));
    let state = || {
        d.sql(
            &root,
            "SELECT DOLT_HASHOF('HEAD') AS head, COUNT(*) AS receipts FROM operation_receipts",
        )
    };
    let before = state();
    assert_eq!(before["rows"][0]["receipts"], 1);
    with_running(&d, &root, |_| {
        let invoke = |item: &str| {
            d.command(&d.binary, cwd)
                .args(["--json", "draft", "apply", "--actor", ACTOR, "--item", item])
                .output()
                .unwrap()
        };
        let collision = format!("{}={}", issue.request, alternate.display());
        issue.edit(|_| {}, "Other payload");
        let conflict = invoke(&collision);
        issue.edit(|_| {}, "Original payload");
        let refused = invoke(&approved);
        assert_eq!(
            (conflict.status.code(), refused.status.code()),
            (Some(5), Some(7))
        );
        assert_eq!(response(conflict, 5)["error"]["code"], "REQUEST_CONFLICT");
        assert_eq!(
            response(refused, 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
    });
    assert_eq!(state(), before);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_incomplete_stored_results_stop_retries() {
    check_receipts("result_json = '{}'");
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_incomplete_stored_evidence_stops_retries() {
    check_receipts(r#"workflow_evidence_json = '{"private":"synthetic-private-field"}'"#);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_unsupported_result_versions_stop_retries() {
    check_receipts("result_json = JSON_SET(result_json, '$.version', 2)");
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_unsupported_evidence_versions_stop_retries() {
    check_receipts("workflow_evidence_json = JSON_SET(workflow_evidence_json, '$.version', 2)");
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_invalid_stored_revisions_stop_retries() {
    check_receipts(
        "result_json = CASE WHEN kind IN ('issue.create', 'issue.update')
             THEN JSON_SET(result_json, '$.issue_revision', 'synthetic-private-field')
             ELSE JSON_SET(result_json, '$.artifact_revision', 'synthetic-private-field') END",
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_invalid_stored_validity_stops_retries() {
    check_receipts(
        "workflow_evidence_json = JSON_SET(workflow_evidence_json, '$.expires_at', '1999-01-01T00:00:00Z')",
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_inconsistent_stored_targets_stop_retries() {
    check_receipts(&format!(
        "result_json = CASE WHEN kind IN ('issue.create', 'issue.update')
             THEN JSON_SET(result_json, '$.issue_id', '{ABSENT}')
             ELSE JSON_SET(result_json, '$.artifact_id', '{ABSENT}') END",
    ));
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_contradictory_stored_areas_stop_retries() {
    check_receipts(&format!(
        "result_json = JSON_SET(result_json, '$.area_id', '{OTHER_AREA}')"
    ));
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_contradictory_stored_evidence_preserves_original_scope() {
    check_receipts(&format!(
        "workflow_evidence_json = CASE WHEN kind = 'artifact.create-for-issue'
         THEN JSON_SET(workflow_evidence_json, '$.link.area_id', '{OTHER_AREA}')
         ELSE JSON_SET(workflow_evidence_json, '$.area_id', '{OTHER_AREA}') END"
    ));
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_oversized_stored_results_preserve_request_conflicts() {
    check_receipts("result_json = JSON_SET(result_json, '$.oversized', REPEAT('x', 262145))");
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_non_object_results_preserve_current_refusals() {
    check_receipts("result_json = '[]'");
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_non_object_evidence_preserves_current_refusals() {
    check_receipts("workflow_evidence_json = '[]'");
}

fn check_receipts(change: &str) {
    let d = Device::new("receipts");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let alternate = d.fixture.0.join("alternate.json");
    let other_area = d.fixture.0.join("other-area.json");
    let (requests, next, denied, issue) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let mut requests = vec![];
        let mut denied = vec![];
        let mut commit = |file: &File, kind: &str| {
            let review = status(&d, cwd, AGENT);
            denied.push(file.decision(&d, &review, kind, "deny"));
            let approved = file.decision(&d, &review, kind, "allow");
            let saved = apply(&d, cwd, AGENT, &[&approved], 0);
            assert_eq!(saved[0]["outcome"], "confirmed");
            requests.push(approved);
            saved[0]["result"].clone()
        };
        let issue = File::new_lite_task(&d, cwd, "Initial");
        // Exercise the v3 fingerprint with v1 result and evidence schemas.
        issue.edit(
            |h| h["acceptance_criteria"] = json!("Compare both totals"),
            "",
        );
        // A separate allowed payload reuses the UUID. It must remain a
        // request conflict even if the original result is unreadable.
        let original = fs::read(&issue.path).unwrap();
        issue.edit(|_| {}, "Another payload");
        let other = issue.decision(&d, &status(&d, cwd, AGENT), "task.create", "allow");
        fs::rename(other.split_once('=').unwrap().1, &alternate).unwrap();
        issue.edit(|h| h["area_id"] = json!(OTHER_AREA), "");
        let review = d.hive(
            cwd,
            &["draft", "status", "--actor", ACTOR, "--area", OTHER_AREA],
            0,
        );
        let other = issue.decision(&d, &review, "task.create", "allow");
        fs::rename(other.split_once('=').unwrap().1, &other_area).unwrap();
        fs::write(&issue.path, original).unwrap();
        commit(&issue, "task.create");
        let update = File::open(&d, cwd, &["edit", "task", ISSUE]);
        update.edit(|_| {}, "Updated Issue body");
        commit(&update, "task.update");
        let artifact = File::open(&d, cwd, &["new", "artifact", "--title", "Initial"]);
        let created = commit(&artifact, "artifact.create");
        let edit = File::open(
            &d,
            cwd,
            &["edit", "artifact", text(&created["artifact_id"])],
        );
        edit.edit(|_| {}, "Updated Artifact body");
        commit(&edit, "artifact.update");
        let linked = File::open(
            &d,
            cwd,
            &[
                "new",
                "artifact",
                "--title",
                "Evidence",
                "--scope",
                &format!("task:{ISSUE}"),
            ],
        );
        commit(&linked, "artifact.create-for-task");

        let batch: Vec<_> = requests.iter().map(String::as_str).collect();
        let replay = apply(&d, cwd, AGENT, &batch, 0);
        assert!(
            replay
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["outcome"] == "replayed")
        );

        let fresh = File::open(&d, cwd, &["new", "artifact", "--title", "Independent"]);
        let review = status(&d, cwd, AGENT);
        let next = fresh.decision(&d, &review, "artifact.create", "allow");
        (requests, next, denied, issue)
    });
    let incomplete_path = d.fixture.0.join("incomplete.json");
    fs::write(&incomplete_path, "{}").unwrap();
    let incomplete = format!("{}={}", issue.request, incomplete_path.display());
    let wrong_evidence = format!("{}={}", issue.request, next.split_once('=').unwrap().1);

    // Every receipt in this isolated, stopped store came from the five
    // approved writes above. Keep the exact request IDs and fingerprints.
    d.sql(&root, &format!(
        "UPDATE operation_receipts SET {change};
         CALL DOLT_COMMIT('-am','Invalid stored payload','--author','Synthetic <fixture@example.invalid>');"
    ));
    let next_id = next.split_once('=').unwrap().0;
    let state = || {
        d.sql(
            &root,
            &format!("SELECT DOLT_HASHOF('HEAD') AS head,
                DOLT_HASHOF_DB('WORKING') AS working, DOLT_HASHOF_DB('STAGED') AS staged,
                (SELECT COUNT(*) FROM operation_receipts) AS receipts,
                (SELECT COUNT(*) FROM operation_receipts WHERE request_id = '{next_id}') AS tail_receipts"),
        )
    };
    let before = state();
    assert_eq!(before["rows"][0]["receipts"], 5);
    assert_eq!(before["rows"][0]["tail_receipts"], 0);
    let retries = with_running(&d, &root, |_| {
        let missing: Vec<_> = requests
            .iter()
            .map(|item| {
                format!(
                    "{}={}",
                    item.split_once('=').unwrap().0,
                    d.fixture.0.join("missing.json").display()
                )
            })
            .collect();
        for decisions in [&denied, &missing] {
            let batch: Vec<_> = decisions.iter().map(String::as_str).collect();
            let refusal = apply(&d, cwd, AGENT, &batch, 7);
            for item in refusal.as_array().unwrap() {
                assert_eq!(item["error"]["code"], "AUTHORITY_UNVERIFIED");
                assert_eq!(item["outcome"], "failed");
            }
        }
        for input in [&incomplete, &wrong_evidence] {
            let refusal = apply(&d, cwd, AGENT, &[input], 7);
            assert_eq!(refusal[0]["error"]["code"], "AUTHORITY_UNVERIFIED");
            assert_eq!(refusal[0]["outcome"], "failed");
        }
        let retried = requests
            .iter()
            .map(|item| {
                d.command(&d.binary, cwd)
                    .args([
                        "--json", "draft", "apply", "--actor", ACTOR, "--item", item, "--item",
                        &next,
                    ])
                    .output()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let original = fs::read(&issue.path).unwrap();
        issue.edit(|_| {}, "Another payload");
        let collision = format!("{}={}", issue.request, alternate.display());
        let conflict = apply(&d, cwd, AGENT, &[&collision], 5);
        assert_eq!(conflict[0]["error"]["code"], "REQUEST_CONFLICT");

        // Either remaining payload can still prove a different Area.
        issue.edit(|h| h["area_id"] = json!(OTHER_AREA), "");
        let other = format!("{}={}", issue.request, other_area.display());
        let refusal = d.hive(
            cwd,
            &[
                "draft", "apply", "--actor", ACTOR, "--area", OTHER_AREA, "--item", &other,
            ],
            7,
        );
        assert_eq!(refusal["error"]["code"], "AUTHORITY_UNVERIFIED");
        fs::write(&issue.path, original).unwrap();
        retried
    });
    for (output, item) in retries.into_iter().zip(&requests) {
        let report = response(output, 8);
        assert_eq!(report["error"]["code"], "COMMIT_UNCERTAIN");
        assert!(!report.to_string().contains("synthetic-private-field"));
        assert!(!report.to_string().contains("fixture-reviewer"));
        let items = &report["context"]["items"];
        assert_eq!(items[0]["request_id"], item.split_once('=').unwrap().0);
        assert_eq!(items[0]["outcome"], "uncertain");
        assert_eq!(items[0]["error"]["code"], "COMMIT_UNCERTAIN");
        assert_eq!(
            items[1],
            json!({"request_id":next_id,"outcome":"not_attempted"})
        );
    }
    assert_eq!(state(), before);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_replays_ordinary_issue_and_artifact_creates() {
    let d = Device::new("ordinary");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let previous = std::env::var_os("HIVE_PREVIOUS_TEST_BIN").map(|bin| Device {
        binary: bin.into(),
        ..d.clone()
    });
    let writer = previous.as_ref().unwrap_or(&d);
    let body = d.fixture.0.join("ordinary.md");
    fs::write(&body, "Synthetic body\n").unwrap();
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        for (record, flag, kind, operation) in [
            ("task", "--type", "task", "task.create"),
            ("artifact", "--kind", "report", "artifact.create"),
        ] {
            let legacy = previous.is_some() && record == "task";
            let schema = if record == "task" && !legacy {
                &["--builtin", "hivetask-rpi-lite"][..]
            } else {
                &[]
            };
            // Use the prior CLI to produce both the v1 draft and its original binding.
            let source = if legacy { writer } else { &d };
            let domain = if legacy { "issue" } else { record };
            let file = File::open(
                source,
                cwd,
                &[&["new", domain, "--title", "Ordinary"][..], schema].concat(),
            );
            file.edit(|_| {}, "Synthetic body\n");
            if legacy {
                let current = status(&d, cwd, AGENT);
                let item = file.item(&current);
                assert_eq!(item["state"], "blocked");
                assert_eq!(item["error"]["code"], "INVALID_ARGUMENT");
                assert!(item.get("request").is_none());
            }
            let review = status(source, cwd, AGENT);
            let original = if legacy { "issue.create" } else { operation };
            let approved = file.decision(source, &review, original, "allow");
            let denied = file.decision(source, &review, original, "deny");
            let (_, evidence) = approved.split_once('=').unwrap();
            let output = writer
                .command(&writer.binary, cwd)
                .args(["--json", domain, "create"])
                .args(schema)
                .args([
                    flag,
                    kind,
                    "--title",
                    "Ordinary",
                    "--actor",
                    ACTOR,
                    "--request-id",
                    &file.request,
                    "--file",
                    path(&body),
                    "--evidence-file",
                    evidence,
                ])
                .output()
                .unwrap();
            let confirmed = response(output, 0);
            assert_eq!(confirmed["data"]["outcome"], "confirmed");
            if legacy {
                // Current decisions use Task vocabulary and the unchanged historical fingerprint.
                let recorded = status(&d, cwd, AGENT);
                assert_eq!(file.item(&recorded)["state"], "recorded");
                for decision in [&approved, &denied] {
                    let (_, path) = decision.split_once('=').unwrap();
                    let mut input: Value =
                        serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                    input["evidence"]["operation"] = json!(operation);
                    fs::write(path, input.to_string()).unwrap();
                }
            }
            let rejected = apply(&d, cwd, AGENT, &[&denied], 7);
            assert_eq!(rejected[0]["error"]["code"], "AUTHORITY_UNVERIFIED");
            let replay = apply(&d, cwd, AGENT, &[&approved], 0);
            assert_eq!(replay[0]["outcome"], "replayed");
            assert_eq!(
                replay[0]["confirmed_commit"],
                confirmed["data"]["confirmed_commit"]
            );
            let result = &confirmed["data"]["result"];
            if legacy {
                assert_eq!(
                    replay[0]["result"],
                    json!({"version":result["version"], "area_id":result["area_id"],
                    "task_id":result["issue_id"],"task_revision":result["issue_revision"],"number":result["number"]})
                );
            } else {
                assert_eq!(replay[0]["result"], *result);
            }
        }
    });
}
