//! The fixture prepares and removes the runtime. Only the observation under
//! test must be read-only. All invocations use a fresh process and isolated XDG.
use super::*;

const CHECKS: [&str; 8] = [
    "selection",
    "runtime",
    "pending",
    "working_set",
    "validation",
    "context",
    "task_ready",
    "stability",
];
const ACTOR: &str = "private-actor-canary";
const EPIC: &str = "01900000-0000-7000-8000-000000000010";
const FEATURE: &str = "01900000-0000-7000-8000-000000000011";
const BUG: &str = "01900000-0000-7000-8000-000000000012";
const BACKLOG: &str = "01900000-0000-7000-8000-000000000013";

fn args<'a>(
    device: &'a Device,
    root: &'a Path,
    id: &'a str,
    policy: &'a Path,
    assets: &'a str,
) -> Vec<&'a str> {
    vec![
        "workspace",
        "readiness",
        "--work-root",
        path(&device.repo),
        "--workspace",
        path(root),
        "--workspace-id",
        id,
        "--area",
        AREA,
        "--project",
        PROJECT,
        "--task",
        ISSUE,
        "--policy-root",
        path(policy),
        "--asset-commit",
        assets,
        "--actor",
        ACTOR,
    ]
}

fn asset_commit(device: &Device, root: &Path) -> String {
    String::from_utf8(checked(
        device
            .command(&device.git, &root.join("assets"))
            .args(["rev-parse", "HEAD"]),
    ))
    .unwrap()
}

fn replace<'a>(args: &[&'a str], flag: &str, value: &'a str) -> Vec<&'a str> {
    let mut copy = args.to_vec();
    let position = copy.iter().position(|arg| *arg == flag).unwrap();
    copy[position + 1] = value;
    copy
}

fn check(report: &Value, status: &str, stopped: Option<&str>) {
    assert_eq!(report["phase"], "before_work");
    assert_eq!(report["local_only"], true);
    assert_eq!(report["status"], status, "{report}");
    if matches!(stopped, Some("selection" | "runtime")) {
        assert!(report["observed_at"].is_null());
    } else {
        assert!(report["observed_at"].as_str().unwrap().ends_with('Z'));
    }
    let checks = report["checks"].as_array().unwrap();
    assert_eq!(checks.len(), CHECKS.len());
    let observations = [
        "matched",
        "owned",
        "absent",
        "clean",
        "valid",
        "verified",
        "ready",
        "rechecked",
    ];
    let mut reached = true;
    for ((row, name), verified) in checks.iter().zip(CHECKS).zip(observations) {
        assert_eq!(row["check"], name);
        let expected = if stopped == Some(name) {
            reached = false;
            status
        } else if reached {
            assert_eq!(row["observed"], verified);
            "pass"
        } else {
            "unverified"
        };
        assert_eq!(row["status"], expected, "{report}");
        for field in ["expected", "observed", "source", "next_action"] {
            assert!(!row[field].as_str().unwrap().is_empty());
        }
    }
    assert_eq!(reached, status == "pass");
}

#[test]
fn readiness_rejects_missing_assertions_and_agent_calls_before_selection() {
    let fixture = Fixture::new();
    let root = fixture.dir("private-root-canary");
    let mut values = vec![
        "workspace",
        "readiness",
        "--workspace",
        path(&root),
        "--workspace-id",
        REQUEST,
        "--project",
        PROJECT,
        "--area",
        AREA,
        "--actor",
        ACTOR,
        "--task",
        ISSUE,
        "--policy-root",
        path(&root),
        "--asset-commit",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ];
    let command = || {
        let mut command = Command::new(
            std::env::var_os("HIVE_RUNTIME_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into()),
        );
        command
            .env_clear()
            .current_dir(&fixture.0)
            .env("HOME", &fixture.0)
            .env("XDG_CONFIG_HOME", &fixture.0);
        command
    };
    let verify = |extra: &[&str], args: &[&str], exit, code| {
        let output = command()
            .arg("--json")
            .args(extra)
            .args(args)
            .output()
            .unwrap();
        let result = response(output, exit);
        assert_eq!(result["error"]["code"], code);
        assert!(!result.to_string().contains("canary"));
    };
    verify(&[], &values, 2, "INVALID_ARGUMENT");
    values.extend(["--work-root", path(&fixture.0)]);
    let output = command().arg("--json").args(&values).output().unwrap();
    let missing = response(output, 4);
    check(&missing["context"], "blocked", Some("selection"));
    assert!(!missing.to_string().contains("canary"));
    verify(&["--agent"], &values, 6, "UNAUTHORIZED");
    let mut missing_actor = values.clone();
    missing_actor.retain(|arg| *arg != "--actor" && *arg != ACTOR);
    verify(&[], &missing_actor, 2, "INVALID_ARGUMENT");
    for extra in [
        &["--role", "drone"],
        &["--invocation-id", REQUEST],
        &["--include-artifact", ISSUE],
        &["--report", "old.json"],
    ] {
        verify(&[], &[&values[..], extra].concat(), 2, "INVALID_ARGUMENT");
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);

    let settings = fixture.0.join(".local/hive/hive.yml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    for malformed in [
        "private-canary: [".to_owned(),
        json!({
            "version": 1, "work_root": root, "workspace": root, "workspace_id": REQUEST,
            "area_id": AREA, "project_id": PROJECT
        })
        .to_string(),
    ] {
        fs::write(&settings, &malformed).unwrap();
        let output = command().arg("--json").args(&values).output().unwrap();
        let invalid = response(output, 2);
        check(&invalid["context"], "fail", Some("selection"));
        assert!(!invalid.to_string().contains("canary"));
        assert_eq!(fs::read_to_string(&settings).unwrap(), malformed);
    }
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn readiness_checks_each_launch_and_only_the_intended_work() {
    let seed = format!(
        "INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}');
         UPDATE issues SET title='Private canary {ABSENT}', body='private-body-canary';
         INSERT INTO issues (id, number, area_id, title, type, status, revision, hold_reason, created_at, updated_at)
         VALUES ('{OTHER_AREA}', 2, '{AREA}', 'Held', 'task', 'todo', '{REV}', 'private-hold-canary', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
                ('{PARENT}', 3, '{AREA}', 'Outside Project', 'task', 'todo', '{REV}', NULL, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
                ('{EPIC}', 4, '{AREA}', 'Synthetic epic', 'epic', 'todo', '{REV}', NULL, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
                ('{FEATURE}', 5, '{AREA}', 'Synthetic feature', 'feature', 'todo', '{REV}', NULL, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
                ('{BUG}', 6, '{AREA}', 'Synthetic bug', 'bug', 'todo', '{REV}', NULL, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
                ('{BACKLOG}', 7, '{AREA}', 'Not selected', 'task', 'backlog', '{REV}', NULL, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO project_issues VALUES ('{PROJECT}', '{OTHER_AREA}'), ('{PROJECT}', '{EPIC}'),
            ('{PROJECT}', '{FEATURE}'), ('{PROJECT}', '{BUG}'), ('{PROJECT}', '{BACKLOG}');
         UPDATE workspace_counters SET next_value=8 WHERE name='issue_number';"
    );
    record_handoff::fixture(&seed, |device, root, policy, port| {
        let config = || {
            device.hive(
                &device.repo,
                &["config", "show", "--scope", "work-root", "--verify-runtime"],
                0,
            )
        };
        let before = config();
        let id = before["data"]["workspace_id"].as_str().unwrap();
        let assets = asset_commit(device, root);
        let args = args(device, root, id, policy, assets.trim());
        let state = device.fixture.0.join("state/hive/workspaces").join(id);
        let guard = state.join("lock");
        let pending = state.join("pending-request.json");
        let contents = || {
            (
                tree(&device.repo),
                tree(&device.fixture.0.join("config")),
                ["active-root.json", "server.json", "lock"].map(|name| {
                    let metadata = fs::metadata(state.join(name)).unwrap();
                    (metadata.ino(), metadata.len(), metadata.modified().unwrap())
                }),
                tree(&root.join("assets")),
            )
        };
        let private = |text: &str| {
            for value in [
                "canary",
                AREA,
                PROJECT,
                ISSUE,
                ABSENT,
                EPIC,
                FEATURE,
                BUG,
                BACKLOG,
                id,
                assets.trim(),
                path(&device.fixture.0),
                path(policy),
                before["data"]["dolt_commit"].as_str().unwrap(),
            ] {
                assert!(!text.contains(value), "Private output");
            }
        };
        let observe = |request: &[&str], exit, status: &str, stopped: Option<&str>| {
            let result = device.hive(&device.repo, request, exit);
            assert_eq!(result["command"], "workspace readiness");
            private(&result.to_string());
            check(
                &result[if exit == 0 { "data" } else { "context" }],
                status,
                stopped,
            );
            result
        };
        let start = contents();
        let ready = device.hive(&device.repo, &["task", "ready"], 0);
        assert_eq!(ready["context"]["db_commit"], before["data"]["dolt_commit"]);
        assert!(ready["data"]["next_cursor"].is_null());
        let listed: std::collections::BTreeSet<_> = ready["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            listed,
            std::collections::BTreeSet::from([ISSUE, FEATURE, BUG])
        );
        let first = observe(&args, 0, "pass", None);
        for id in [EPIC, BACKLOG, OTHER_AREA] {
            observe(
                &replace(&args, "--task", id),
                4,
                "blocked",
                Some("task_ready"),
            );
        }
        for id in [FEATURE, BUG] {
            observe(&replace(&args, "--task", id), 0, "pass", None);
        }
        let text = device
            .command(&device.binary, &device.repo)
            .args(&args)
            .output()
            .unwrap();
        assert!(text.status.success() && text.stderr.is_empty());
        let text = String::from_utf8(text.stdout).unwrap();
        private(&text);
        assert!(text.contains("local_only") && text.contains("task_ready"));
        let failed = replace(&args, "--project", ABSENT);
        let text = device
            .command(&device.binary, &device.repo)
            .args(&failed)
            .output()
            .unwrap();
        assert!(!text.status.success() && text.stdout.is_empty());
        let text = String::from_utf8(text.stderr).unwrap();
        private(&text);
        assert!(text.contains("fail at selection") && text.contains("unverified"));
        for (flag, value) in [
            ("--workspace-id", ABSENT),
            ("--workspace", path(&device.repo)),
            ("--area", ABSENT),
            ("--project", ABSENT),
            ("--task", "#1"),
        ] {
            observe(&replace(&args, flag, value), 2, "fail", Some("selection"));
        }
        observe(
            &replace(&args, "--task", ABSENT),
            3,
            "fail",
            Some("context"),
        );
        let obsolete = device.hive(&device.repo, &[&args[..], &["--bot", ABSENT]].concat(), 2);
        assert_eq!(obsolete["error"]["code"], "INVALID_ARGUMENT");
        assert!(obsolete.get("data").is_none());
        private(&obsolete.to_string());
        observe(
            &replace(&args, "--task", PARENT),
            2,
            "fail",
            Some("context"),
        );
        observe(
            &replace(&args, "--policy-root", path(&device.repo)),
            4,
            "fail",
            Some("context"),
        );
        observe(
            &[&args[..], &["--port", "1"]].concat(),
            7,
            "unverified",
            Some("runtime"),
        );
        let evidence = device.fixture.0.join("receipt.json");
        fs::write(
            &evidence,
            r#"{"version":1,"handoff":{"id":"private-body-canary"}}"#,
        )
        .unwrap();
        observe(
            &[&args[..], &["--evidence-file", path(&evidence)]].concat(),
            7,
            "unverified",
            Some("context"),
        );
        let untracked = root.join("assets/private-asset-canary");
        fs::write(&untracked, "private-asset-canary").unwrap();
        observe(&args, 5, "fail", Some("context"));
        fs::remove_file(untracked).unwrap();
        let lock = fs::File::open(&guard).unwrap();
        // SAFETY: The descriptor remains open during this contention test.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        observe(&args, 5, "unverified", Some("runtime"));
        drop(lock);
        assert_eq!(start, contents());
        fs::write(&pending, "private-pending-canary").unwrap();
        let blocked = device.hive(&device.repo, &args, 4);
        assert_eq!(
            fs::read_to_string(&pending).unwrap(),
            "private-pending-canary"
        );
        fs::remove_file(&pending).unwrap();
        private(&blocked.to_string());
        check(&blocked["context"], "blocked", Some("pending"));
        interrupt_observation(device, &args, &state);
        assert_eq!(before, config());
        assert_eq!(start, contents());

        let portable = device.worktree("portable");
        let bindings = device.bindings(root, id, "trial", "assigned");
        device.hive(
            &portable,
            &[
                "config",
                "setup",
                "--workspace-slug",
                "trial",
                "--area",
                "fixture",
                "--project",
                "assigned",
            ],
            0,
        );
        let attached = replace(&args, "--work-root", path(&portable));
        check(&device.hive(&portable, &attached, 0)["data"], "pass", None);
        fs::remove_file(&bindings).unwrap();
        let missing = device.hive(&portable, &attached, 4);
        check(&missing["context"], "blocked", Some("selection"));
        assert!(!bindings.exists());

        device.hive(
            &device.repo,
            &["workspace", "stop", "--workspace", path(root)],
            0,
        );
        observe(&args, 7, "unverified", Some("runtime"));
        device.hive(
            &device.repo,
            &[
                "workspace",
                "start",
                "--workspace",
                path(root),
                "--dolt-bin",
                path(&device.dolt),
                "--port",
                port,
            ],
            0,
        );
        assert_eq!(before, config());
        let current = observe(&args, 0, "pass", None);
        assert_ne!(first["data"]["observed_at"], current["data"]["observed_at"]);
        assert_eq!(first["data"]["checks"], current["data"]["checks"]);
        assert!(!pending.exists());

        // A separate offline fixture operation leaves both staged and
        // unstaged changes. The observation must refuse and preserve them.
        device.hive(
            &device.repo,
            &["workspace", "stop", "--workspace", path(root)],
            0,
        );
        device.sql(
            root,
            "UPDATE issues SET title='Staged canary' WHERE number=1;
            CALL DOLT_ADD('issues'); UPDATE issues SET title='Working canary' WHERE number=1;",
        );
        device.hive(
            &device.repo,
            &[
                "workspace",
                "start",
                "--workspace",
                path(root),
                "--dolt-bin",
                path(&device.dolt),
                "--port",
                port,
            ],
            0,
        );
        for _ in 0..2 {
            observe(&args, 5, "fail", Some("working_set"));
        }
        assert_eq!(before, config());
    });
}

// Pause the test process during policy verification and change only the
// disposable fixture. A missing launch record must discard provisional passes.
fn interrupt_observation(device: &Device, args: &[&str], state: &Path) {
    let barrier = device.fixture.dir("barrier");
    let wrapper = barrier.join("git");
    fs::write(
        &wrapper,
        r#"#!/bin/sh
if [ ! -e "$GATE/release" ]; then
  : > "$GATE/entered"
  n=0
  while [ ! -e "$GATE/release" ]; do
    n=$((n + 1))
    [ "$n" -lt 1500 ] || exit 1
    /bin/sleep 0.02
  done
fi
exec "$REAL_GIT" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = device
        .command(&device.binary, &device.repo)
        .env("PATH", &barrier)
        .env("GATE", &barrier)
        .env("REAL_GIT", &device.git)
        .arg("--json")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !barrier.join("entered").exists() {
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let lock = fs::File::open(state.join("lock")).unwrap();
    // SAFETY: The descriptor is live. The shared guard must reject exclusive access.
    assert_ne!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let record = state.join("server.json");
    let saved = barrier.join("saved");
    fs::rename(&record, &saved).unwrap();
    fs::write(barrier.join("release"), "").unwrap();
    let output = child.wait_with_output().unwrap();
    fs::rename(&saved, &record).unwrap();
    let result = response(output, 7);
    check(&result["context"], "unverified", Some("runtime"));
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn readiness_fails_closed_on_committed_validation_errors() {
    record_handoff::fixture(
        "UPDATE workspace_counters SET next_value=1 WHERE name='issue_number';",
        |device, root, policy, _| {
            let configured =
                device.hive(&device.repo, &["config", "show", "--scope", "work-root"], 0);
            let id = configured["data"]["workspace_id"].as_str().unwrap();
            let request = args(
                device,
                root,
                id,
                policy,
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            );
            let result = device.hive(&device.repo, &request, 4);
            check(&result["context"], "fail", Some("validation"));
            assert!(result["error"]["details"].is_null());
        },
    );
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn readiness_refuses_unclaimable_issue_metadata() {
    let mut seed = format!(
        "UPDATE issues SET title='   ';
         INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at)
         VALUES ('{BUG}', 2, '{AREA}', 'Synthetic bug', 'bug', 'todo', ' invalid', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}'), ('{PROJECT}', '{BUG}');
         UPDATE workspace_counters SET next_value=9 WHERE name='issue_number';"
    );
    let bad_revision = "01900000-0000-7000-8000-000000000021";
    let bad_reviewer = "01900000-0000-7000-8000-000000000022";
    for (number, dependent, revision, reviewer) in [
        (3, bad_revision, " invalid", "reviewer"),
        (4, bad_reviewer, REV, " reviewer"),
        (5, FEATURE, REV, "reviewer"),
    ] {
        let prerequisite = format!("01900000-0000-7000-8000-00000000003{number}");
        let done_number = number + 3;
        seed.push_str(&format!(
            "INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at, closed_at, closed_by_ref, resolution_note)
             VALUES ('{dependent}', {number}, '{AREA}', 'Dependent', 'feature', 'todo', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), NULL, NULL, NULL),
                    ('{prerequisite}', {done_number}, '{AREA}', 'Done', 'task', 'done', '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), '{reviewer}', 'Complete');
             INSERT INTO project_issues VALUES ('{PROJECT}', '{dependent}');
             INSERT INTO issue_dependencies VALUES ('{dependent}', '{prerequisite}');"
        ));
    }
    record_handoff::fixture(&seed, |device, root, policy, _| {
        let config = device.hive(&device.repo, &["config", "show", "--scope", "work-root"], 0);
        let id = config["data"]["workspace_id"].as_str().unwrap();
        let assets = asset_commit(device, root);
        let request = args(device, root, id, policy, assets.trim());
        let positive = device.hive(&device.repo, &replace(&request, "--task", FEATURE), 0);
        check(&positive["data"], "pass", None);
        for issue in [ISSUE, BUG, bad_revision, bad_reviewer] {
            let result = device.hive(&device.repo, &replace(&request, "--task", issue), 4);
            check(&result["context"], "fail", Some("task_ready"));
            assert_eq!(result["error"]["code"], "INVALID_RECORD");
        }
    });
}
