use super::dolt_fixture::{CASE_INSENSITIVE, Fixture, id, register_fixture, seed_sql};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, net::TcpListener, process::Command, time::Instant};

fn measure(mut command: Command) -> (Value, u128) {
    let start = Instant::now();
    let output = command.output().expect("launch Hive");
    let elapsed = start.elapsed().as_micros();
    assert!(
        output.status.success(),
        "Hive failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (
        serde_json::from_slice(&output.stdout).expect("Hive JSON output"),
        elapsed,
    )
}

pub(super) fn sample(number: usize) -> Value {
    let (workspace_id, area, revision, issue, project, request) =
        (id(1), id(3), id(4), id(11), id(25), id(51));
    let seed = format!(
        "{} INSERT INTO projects VALUES ('{project}', 'Benchmark', NULL, 'active', '{revision}');",
        seed_sql(CASE_INSENSITIVE)
    );
    let mut fixture = Fixture::initialize(&seed);
    let workspace = fixture.root.join("workspace");
    let state_home = fixture.root.join("state");
    let state = state_home.join("hive/workspaces").join(&workspace_id);
    register_fixture(&fixture, &workspace, &state);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    fixture.port = listener.local_addr().unwrap().port();
    let port = fixture.port.to_string();
    let hive = |args: &[&str]| {
        let binary =
            std::env::var_os("HIVE_BENCH_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into());
        assert!(
            std::path::Path::new(&binary).is_absolute(),
            "HIVE_BENCH_BIN must be absolute"
        );
        let mut cmd = Command::new(binary);
        cmd.env_clear()
            .env("HOME", fixture.root.join("home"))
            .env("XDG_STATE_HOME", &state_home)
            .current_dir(&fixture.root)
            .args(["--json", "--workspace"])
            .arg(&workspace)
            .args(args);
        cmd
    };
    let actor = "fixture-planner";
    // Receipts retain the storage operation across public CLI renames.
    let payload = json!([
        1,
        "project.add-issue",
        workspace_id,
        actor,
        project,
        issue,
        area,
        revision,
        revision
    ]);
    let evidence = json!({
        "decision": "allow",
        "evidence": {
            "version": 1,
            "operation": "project.add-task",
            "workspace_id": workspace_id,
            "request_id": request,
            "fingerprint": format!("{:x}", Sha256::digest(payload.to_string().as_bytes())),
            "actor_ref": actor,
            "membership": {
                "project_id": project,
                "task_id": issue,
                "area_id": area,
                "expected_project_revision": revision,
                "expected_task_revision": revision
            },
            "authorization_ref": "fixture-authorization",
            "evidence_id": "fixture-evidence",
            "revision": "r1",
            "source_ref": "fixture-source",
            "issuer_ref": "fixture-issuer",
            "valid_from": "2020-01-01T00:00:00Z",
            "expires_at": "2099-01-01T00:00:00Z",
            "withdrawn": false
        }
    });
    fs::write(fixture.root.join("decision.json"), evidence.to_string()).unwrap();
    let project_match = format!("{project}={revision}");
    let issue_match = format!("{issue}={revision}");
    let add = || {
        hive(&[
            "project",
            "add-task",
            &project,
            &issue,
            "--area",
            &area,
            "--if-match",
            &project_match,
            "--if-match",
            &issue_match,
            "--workspace-id",
            &workspace_id,
            "--database",
            "db",
            "--port",
            &port,
            "--request-id",
            &request,
            "--actor",
            actor,
            "--evidence-file",
            "decision.json",
        ])
    };
    drop(listener);
    let result = std::panic::catch_unwind(|| {
        measure(hive(&[
            "workspace",
            "start",
            "--dolt-bin",
            fixture.dolt.to_str().unwrap(),
            "--port",
            &port,
        ]));
        let (status, status_us) = measure(hive(&["workspace", "status"]));
        assert_eq!(status["data"]["runtime"]["process"], "pid_start_verified");
        let (first, write_us) = measure(add());
        assert_eq!(first["data"]["outcome"], "confirmed");
        assert_eq!(first["data"]["result"]["project_id"], project);
        assert_eq!(first["data"]["result"]["membership"]["task_id"], issue);
        let (second, replay_us) = measure(add());
        assert_eq!(second["data"]["outcome"], "replayed");
        for key in ["confirmed_commit", "result"] {
            assert_eq!(first["data"][key], second["data"][key]);
        }
        (
            json!({
                "sample": number,
                "workspace_status_us": status_us,
                "project_add_task_us": write_us,
                "project_add_task_replay_us": replay_us
            }),
            first,
        )
    });
    if state.join("server.json").exists()
        && !hive(&["workspace", "stop"])
            .output()
            .is_ok_and(|o| o.status.success())
    {
        let root = fixture.root.clone();
        std::mem::forget(fixture);
        panic!(
            "Failed to stop benchmark runtime; fixture retained at {}",
            root.display()
        );
    }
    let (sample, first) = result.unwrap_or_else(|error| std::panic::resume_unwind(error));
    let result = &first["data"]["result"];
    assert_eq!(result["membership"]["area_id"], area);
    for (name, value) in [
        ("Project", &result["project_revision"]),
        ("Task", &result["membership"]["task_revision"]),
    ] {
        assert!(
            value
                .as_str()
                .is_some_and(|value| !value.is_empty() && value != revision),
            "{name} revision did not advance from {revision}: {value}"
        );
    }
    // Read the store after replay and shutdown to leave the timed calls undisturbed.
    let database = workspace.join("db");
    let head = fixture.local_at(
        &database,
        &["sql", "-r", "csv", "-q", "SELECT DOLT_HASHOF('main')"],
        None,
    );
    let head = head.lines().nth(1).expect("Dolt main commit");
    assert_eq!(first["data"]["confirmed_commit"].as_str(), Some(head));
    let query = format!(
        "SELECT m.project_id, m.issue_id, i.area_id,
                p.revision AS project_revision, i.revision AS issue_revision
         FROM project_issues AS OF '{head}' m
         JOIN projects AS OF '{head}' p ON p.id = m.project_id
         JOIN issues AS OF '{head}' i ON i.id = m.issue_id
         WHERE m.project_id = '{project}' AND m.issue_id = '{issue}'"
    );
    let stored = fixture.local_at(&database, &["sql", "-r", "json", "-q", &query], None);
    let stored: Value = serde_json::from_str(&stored).expect("Dolt committed membership query");
    assert_eq!(
        stored["rows"],
        json!([{
            "project_id": project,
            "issue_id": issue,
            "area_id": area,
            "project_revision": result["project_revision"],
            "issue_revision": result["membership"]["task_revision"],
        }]),
        "committed membership and revisions at {head}"
    );
    sample
}
