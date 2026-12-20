use super::*;

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn installed_diagnostics_distinguish_recovery_from_the_current_receipt() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let initial = storage_state(&mut reader);
    let request = id(80);
    let input = "private-input.md";
    fs::write(trial.fixture.root.join("work").join(input), "private-body").unwrap();
    let args = [
        "artifact",
        "create",
        "--kind",
        "report",
        "--title",
        "private-title",
        "--file",
        input,
        "--actor",
        "private-actor",
        "--request-id",
        &request,
    ];
    let preview = trial.preview(&args);
    let review = preview["review_id"].as_str().unwrap();
    let now = fixture_now();
    let start = fixture_timestamp(now - time::Duration::hours(1));
    let end = fixture_timestamp(now + time::Duration::hours(1));
    let refs = provenance(&start, &end, "private-issuer", "private-evidence");
    let write = [
        &args[..],
        &["--decision", "allow", "--review-id", review],
        &refs,
    ]
    .concat();
    let traced = |args: &[&str], exit| {
        let output = trial
            .command(args)
            .env("HIVE_DIAGNOSTICS", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(exit));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let log = String::from_utf8(output.stderr).unwrap();
        for private in [
            "private-",
            &request,
            review,
            &id(1),
            trial.fixture.root.to_str().unwrap(),
        ] {
            assert!(!log.contains(private));
        }
        let event: Value = serde_json::from_str(&log).unwrap();
        assert_eq!(event["command"], "artifact create");
        (report, event)
    };

    let denied = [&["--agent", "--agent-role", "queen"][..], &write].concat();
    let (report, event) = traced(&denied, 6);
    assert_eq!(report, trial.run(&denied, 6));
    assert_eq!(event["role"], "queen");
    assert_eq!(event["stage"], "authorization");
    assert_eq!(storage_state(&mut reader), initial);

    let (written, event) = traced(&write, 0);
    assert_eq!(written["data"]["outcome"], "confirmed");
    assert_eq!(event["receipts"], json!({"confirmed": 1, "replayed": 0}));
    let stages = event["stages"].as_array().unwrap();
    for stage in [
        "runtime",
        "connect",
        "snapshot",
        "database",
        "workflow",
        "validation",
        "write",
        "commit",
        "confirmation",
    ] {
        assert!(stages.iter().any(|s| s["stage"] == stage), "{stage}");
    }
    let committed = storage_state(&mut reader);
    assert_ne!(initial.0, committed.0);

    // Another request still has a live session. Neither invocation can
    // resolve it or serve the already committed Artifact receipt.
    let mut prior = connect_owned(&trial.state, &trial.port, "writer");
    let session = prior
        .query_first("SELECT CONNECTION_ID()")
        .unwrap()
        .unwrap();
    let marker = trial.state.join("pending-request.json");
    let intent = write_note_pending_fixture(&trial.state, &id(81), &committed.0, session);
    let plain = trial.run(&write, 8);
    let (uncertain, event) = traced(&write, 8);
    assert_eq!(uncertain, plain);
    assert_eq!(event["outcome"], "uncertain");
    assert_eq!(event["stage"], "recovery");
    assert_eq!(event["error_code"], "COMMIT_UNCERTAIN");
    assert_eq!(event["pending_observed"], true);
    assert!(event.get("recoveries").is_none() && event.get("receipts").is_none());
    assert_eq!(fs::read_to_string(&marker).unwrap(), intent);
    assert_eq!(storage_state(&mut reader), committed);

    drop(prior);
    wait_for_session_exit(&mut reader, session);
    let (replay, event) = traced(&write, 0);
    assert!(!marker.exists());
    assert_eq!(
        event["recoveries"],
        json!({"confirmed": 0, "rolled_back": 1})
    );
    assert_eq!(event["receipts"], json!({"confirmed": 0, "replayed": 1}));
    assert_eq!(replay, trial.run(&write, 0));
    assert_eq!(replay["data"]["confirmed_commit"], committed.0);
    assert_eq!(replay["data"]["result"], written["data"]["result"]);
    assert_eq!(storage_state(&mut reader), committed);
}
