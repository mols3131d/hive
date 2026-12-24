use super::*;

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG, Python 3, loopback and Linux pidfds"]
fn summary_binds_the_committed_revision_even_when_detail_is_too_large() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let device = &a.device;
    let root = device.fixture.dir("source-data");
    let id = init(device, &root);
    a.enroll(&b, &id, Some(&root));
    with_running(device, &root, |_| {
        let write = |change: &[&str]| Request::preview(device, &root, change).confirm(device);
        let area = write(&["area", "create", "--slug", "trial", "--name", "Trial"]);
        let file = device.fixture.0.join("body");
        let mut body = b"Private".to_vec();
        body.resize(65_530, b'x');
        fs::write(&file, body).unwrap();
        let issue = write(&[
            "issue",
            "create",
            "--area",
            text(&area["result"]["area_id"]),
            "--type",
            "task",
            "--title",
            "Secret title",
            "--file",
            path(&file),
        ]);
        device.error(
            &device.repo,
            &["issue", "show", "#1", "--workspace", path(&root)],
            2,
            "CONTEXT_LIMIT",
        );

        let args = view_args("#1");
        let preview = a.sync(&id, "view", &args, 0);
        let uuid = text(&issue["result"]["issue_id"]);
        let revision = text(&issue["result"]["issue_revision"]);
        let commit = text(&issue["confirmed_commit"]);
        let fingerprint = Sha256::digest(format!("{commit}{uuid}{revision}"));
        let markdown = text(&preview["readme"]);
        assert!(markdown.contains(&format!("{fingerprint:x}")));
        assert!(markdown.contains("Status: backlog"));
        for private in ["Secret title", "Private", uuid, revision, commit] {
            assert!(!preview.to_string().contains(private));
        }
        let by_id = a.sync(&id, "view", &view_args(uuid), 0);
        assert_eq!(by_id["readme"], markdown);
        assert_ne!(by_id["approval"], preview["approval"]);

        let publish = [&args[..], &["--approve", text(&preview["approval"])]].concat();
        let sent = a.sync(&id, "view", &publish, 0);
        assert_eq!(sent["published"], true);
        let stale = a.sync_response(&id, "view", &publish, 5);
        assert_eq!(stale["error"]["code"], "STALE_REVISION");
        let next = a.sync(&id, "view", &args, 0);
        assert_eq!(next["parent"], sent["commit"]);
        assert!(text(&next["readme"]).ends_with(markdown));
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG, Python 3, loopback and Linux pidfds"]
fn summary_validates_the_selected_issue_and_claim_without_relation_diagnostics() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let device = &a.device;
    let root = device.fixture.dir("source-data");
    let id = init(device, &root);
    a.enroll(&b, &id, Some(&root));

    // Put an invalid label ID in the first page of a long relation list.
    // Only the detail read should validate this reference.
    let labels = (0..30)
        .map(|i| {
            let version = if i == 0 { 4 } else { 7 };
            format!("('01900000-0000-{version}000-8000-{i:012}', 'Private {i}', '{REV}')")
        })
        .collect::<Vec<_>>()
        .join(",");
    device.sql(
        &root,
        &format!(
            "INSERT INTO areas (id, slug, name, revision) VALUES ('{AREA}', 'trial', 'Trial', '{REV}');
             INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at) VALUES
                ('{ISSUE}', 1, '{AREA}', 'Labels', 'task', 'todo', '{REV}', NOW(), NOW()),
                ('01900000-0000-7000-8000-000000000011', 2, '{AREA}', 'No Claim', 'task', 'in-progress', '{REV}', NOW(), NOW()),
                ('01900000-0000-4000-8000-000000000012', 3, '{AREA}', 'Invalid ID', 'task', 'todo', '{REV}', NOW(), NOW()),
                ('01900000-0000-7000-8000-000000000013', 4, '{AREA}', 'Revision', 'task', 'todo', '', NOW(), NOW());
             UPDATE workspace_counters SET next_value = 5 WHERE name = 'issue_number';
             INSERT INTO labels (id, name, revision) VALUES {labels};
             INSERT INTO issue_labels SELECT '{ISSUE}', id FROM labels;
             CALL DOLT_COMMIT('-am', 'Synthetic view cases', '--author', 'Synthetic <fixture@example.invalid>');"
        ),
    );
    with_running(device, &root, |_| {
        let detail = device.error(
            &device.repo,
            &["issue", "show", "#1", "--workspace", path(&root)],
            4,
            "CONSTRAINT_VIOLATION",
        );
        assert_eq!(
            detail["error"]["details"]["diagnostics"][0]["table"],
            "issue_labels"
        );
        let preview = a.sync(&id, "view", &view_args("#1"), 0);
        assert!(text(&preview["readme"]).contains("Status: todo"));
        assert!(!preview.to_string().contains("Private"));

        for (selector, code) in [("#2", "INVALID_CLAIM_STATE"), ("#3", "INVALID_ID")] {
            let reply = a.sync_response(&id, "view", &view_args(selector), 4);
            assert_eq!(reply["error"]["code"], "CONSTRAINT_VIOLATION");
            assert_eq!(reply["error"]["details"]["diagnostics"][0]["code"], code);
        }
        for (selector, exit, code) in [
            ("#4", 5, "STALE_REVISION"),
            ("#5", 3, "NOT_FOUND"),
            ("#0", 2, "INVALID_ARGUMENT"),
        ] {
            let reply = a.sync_response(&id, "view", &view_args(selector), exit);
            assert_eq!(reply["error"]["code"], code);
        }
    });
}
