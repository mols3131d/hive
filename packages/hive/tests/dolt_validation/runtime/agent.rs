use super::*;

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn installed_agent_preserves_ordinary_workflow() {
    let workspace = id(1);
    let area = id(2);
    let revision = id(4);
    let issue = id(10);
    let hidden = id(11);
    let second = id(12);
    let claim = id(13);
    let project = id(20);
    let other = id(21);
    let seed = format!(
        "{}
        INSERT INTO areas (id, slug, name, revision) VALUES ('{area}', 'fixture', 'Fixture', '{revision}');
        INSERT INTO projects (id, name, status, revision) VALUES
          ('{project}', 'Assigned', 'active', '{revision}'),
          ('{other}', 'Outside', 'active', '{revision}');
        INSERT INTO issues (id, number, area_id, title, type, status, priority, revision, created_at, updated_at) VALUES
          ('{hidden}', 2, '{area}', 'Outside record', 'epic', 'todo', 1, '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
          ('{issue}', 1, '{area}', 'Assigned record', 'task', 'in-progress', 0, '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
          ('{second}', 3, '{area}', 'Second assigned record', 'task', 'todo', 2, '{revision}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
        INSERT INTO issue_claims VALUES ('{issue}', '{claim}', 'fixture-holder', UTC_TIMESTAMP(6));
        UPDATE issues SET parent_id = '{hidden}' WHERE id = '{issue}';
        UPDATE issues SET acceptance_criteria = 'Synthetic acceptance' WHERE id = '{second}';
        INSERT INTO project_issues VALUES ('{project}', '{issue}'), ('{other}', '{hidden}'), ('{project}', '{second}');
        UPDATE workspace_counters SET next_value = 4 WHERE name = 'issue_number';",
        empty_seed_sql(CASE_INSENSITIVE)
    );
    let fixture = Fixture::initialize(&seed);
    let root = fixture.root.join("workspace");
    let state_home = fixture.root.join("state");
    let state = state_home.join("hive/workspaces").join(&workspace);
    register_fixture(&fixture, &root, &state);
    let work_root = fixture.root.join("work");
    let settings = work_root.join(".local/hive/hive.yml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let selection = serde_json::json!({
        "version": 1, "work_root": work_root, "workspace": root,
        "workspace_id": workspace, "area_id": area, "project_id": project
    });
    fs::write(&settings, selection.to_string()).unwrap();
    let listener = TcpListener::bind((HOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);

    let lifecycle = |args: &[&str]| {
        lifecycle_command(&fixture, &root, &state_home)
            .args(args)
            .output()
            .unwrap()
    };
    let start = lifecycle(&[
        "start",
        "--dolt-bin",
        fixture.dolt.to_str().unwrap(),
        "--port",
        &port,
    ]);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stdout)
    );
    let checks = std::panic::catch_unwind(|| {
        let (reader, password) = fixture_credentials(&state, "reader");
        let mut connection = connect_owned(&state, &port, "reader");
        let baseline = storage_state(&mut connection);
        let command = |binary: &std::ffi::OsStr| {
            let mut command = Command::new(binary);
            command
                .env_clear()
                .env("HOME", fixture.root.join("home"))
                .env("XDG_STATE_HOME", &state_home)
                .env("HIVE_AGENT_ROLE", "queen")
                .env("HIVE_DOLT_USER", &reader)
                .env("HIVE_DOLT_PASSWORD", &password)
                .current_dir(&work_root);
            command
        };
        let installed = std::env::var_os("HIVE_RUNTIME_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into());
        let invoke = |args: &[&str]| {
            let output = command(&installed).args(args).output().unwrap();
            println!(
                "exit={:?}\nstdout:\n{}\nstderr:\n{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            output
        };
        let run = |caller: &[&str], args: &[&str], expected| -> Value {
            let args: Vec<_> = ["--json"]
                .into_iter()
                .chain(caller.iter().copied())
                .chain(args.iter().copied())
                .collect();
            let output = invoke(&args);
            assert_eq!(output.status.code(), Some(expected), "{output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            if expected == 6 {
                assert_eq!(report["error"]["code"], "UNAUTHORIZED");
                assert!(report.get("context").is_none() && report.get("data").is_none());
            }
            report
        };
        let operator = &[][..];
        let agent = &["--agent"][..];
        let endpoint = [
            "--workspace-id",
            &workspace,
            "--database",
            "db",
            "--port",
            &port,
        ];
        let explicit_show = [["issue", "show", "#1"].as_slice(), &endpoint].concat();
        let expected_show = run(operator, &explicit_show, 0);
        assert_eq!(expected_show["data"]["issue"]["parent_id"], hidden);
        assert_eq!(expected_show["data"]["claim_id"], claim);
        for caller in [operator, agent] {
            assert_eq!(run(caller, &explicit_show, 0), expected_show);
            assert_eq!(
                run(caller, &["--work-root", ".", "issue", "show", &issue], 0),
                expected_show
            );
            assert_eq!(
                run(caller, &["--work-root", ".", "issue", "list"], 0)["data"]["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                run(
                    caller,
                    &["--work-root", ".", "issue", "list", "--project", &other],
                    0
                )["data"]["items"][0]["id"],
                hidden
            );
            run(caller, &["--work-root", ".", "issue", "ready"], 0);
            run(caller, &["--work-root", ".", "issue", "blocked"], 0);
            run(caller, &["--work-root", ".", "project", "show"], 0);
            run(
                caller,
                &[["project", "list"].as_slice(), &endpoint].concat(),
                0,
            );
        }
        let page = run(agent, &["issue", "list", "--limit", "1"], 0);
        let cursor = page["data"]["next_cursor"].as_str().unwrap();
        let second_page = run(
            agent,
            &["issue", "list", "--limit", "1", "--cursor", cursor],
            0,
        );
        assert_eq!(second_page["data"]["items"][0]["id"], second);
        assert_eq!(second_page["data"]["truncated"], false);
        assert_eq!(storage_state(&mut connection), baseline);

        let config_home = fixture.root.join("home/.config/hive");
        fs::create_dir_all(&config_home).unwrap();
        let global = config_home.join("config.yml");
        let config = "version: 1\noutput:\n  format: json\n";
        fs::write(&global, config).unwrap();
        let output = invoke(&[
            "--agent",
            "workspace",
            "stop",
            "--workspace",
            root.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(6));
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["code"],
            "UNAUTHORIZED"
        );
        let output = invoke(&["--agent", "--format", "text", "config", "setup"]);
        assert_eq!(output.status.code(), Some(6));
        assert!(output.stdout.is_empty());
        assert!(
            std::str::from_utf8(&output.stderr)
                .unwrap()
                .contains("unavailable")
        );
        assert_eq!(fs::read_to_string(&global).unwrap(), config);

        let artifact_file = work_root.join("artifact.md");
        let approval = work_root.join("decision.json");
        let file = artifact_file.to_str().unwrap();
        let evidence = approval.to_str().unwrap();
        let actor = "fixture-author";
        let now = fixture_now();
        let authorize = |request: &str, operation: &str, payload: Value, claims: Value| {
            let mut declaration = serde_json::json!({
                "version": 1, "operation": operation, "workspace_id": workspace,
                "request_id": request, "fingerprint": hash(payload.to_string().as_bytes()), "actor_ref": actor,
                "authorization_ref": "fixture-authorization", "evidence_id": "fixture-decision",
                "revision": "r1", "source_ref": "fixture-source", "issuer_ref": "fixture-issuer",
                "valid_from": fixture_timestamp(now - time::Duration::hours(1)),
                "expires_at": fixture_timestamp(now + time::Duration::hours(1)),
                "withdrawn": false,
            });
            declaration
                .as_object_mut()
                .unwrap()
                .extend(claims.as_object().unwrap().clone());
            fs::write(
                &approval,
                serde_json::json!({"decision": "allow", "evidence": declaration}).to_string(),
            )
            .unwrap();
        };
        use serde_json::json;

        let artifact_body = "Synthetic agent result";
        fs::write(&artifact_file, artifact_body).unwrap();
        let artifact_request = id(30);
        authorize(
            &artifact_request,
            "artifact.create",
            json!([
                1,
                "artifact.create",
                workspace,
                area,
                actor,
                revision,
                "report",
                "Fixture result",
                hash(artifact_body.as_bytes())
            ]),
            json!({"area_id": area, "expected_area_revision": revision}),
        );
        let area_match = format!("{area}={revision}");
        let artifact = run(
            agent,
            &[
                "artifact",
                "create",
                "--area",
                &area,
                "--if-match",
                &area_match,
                "--kind",
                "report",
                "--title",
                "Fixture result",
                "--file",
                file,
                "--actor",
                actor,
                "--request-id",
                &artifact_request,
                "--evidence-file",
                evidence,
            ],
            0,
        );
        let artifact_id = artifact["data"]["result"]["artifact_id"].as_str().unwrap();
        let artifact_scope = format!("area:{area}");
        for caller in [operator, agent] {
            assert_eq!(
                run(
                    caller,
                    &["artifact", "show", artifact_id, "--scope", &artifact_scope],
                    0
                )["data"]["artifact"]["body"],
                artifact_body
            );
            assert_eq!(
                run(
                    caller,
                    &[
                        ["artifact", "list", "--scope", &artifact_scope].as_slice(),
                        &endpoint
                    ]
                    .concat(),
                    0
                )["data"]["items"][0]["id"],
                artifact_id
            );
        }

        let body = "Synthetic reviewed Artifact";
        fs::write(&artifact_file, body).unwrap();
        let request = id(34);
        let artifact_revision = artifact["data"]["result"]["artifact_revision"]
            .as_str()
            .unwrap();
        authorize(
            &request,
            "artifact.update",
            json!([
                1,
                "artifact.update",
                workspace,
                area,
                artifact_id,
                actor,
                artifact_revision,
                hash(body.as_bytes())
            ]),
            json!({"area_id": area, "artifact_id": artifact_id, "expected_artifact_revision": artifact_revision}),
        );
        let expected_artifact = format!("{artifact_id}={artifact_revision}");
        let update_artifact = [
            "artifact",
            "update",
            artifact_id,
            "--area",
            &area,
            "--if-match",
            &expected_artifact,
            "--file",
            file,
            "--actor",
            actor,
            "--request-id",
            &request,
            "--evidence-file",
            evidence,
        ];
        let confirmed_artifact = run(agent, &update_artifact, 0);
        assert_eq!(confirmed_artifact["data"]["outcome"], "confirmed");
        let explicit_artifact = [
            ["--workspace", root.to_str().unwrap()].as_slice(),
            &update_artifact,
            &endpoint,
        ]
        .concat();
        let replayed_artifact = run(agent, &explicit_artifact, 0);
        assert_eq!(replayed_artifact["data"]["outcome"], "replayed");
        assert_eq!(
            replayed_artifact["data"]["confirmed_commit"],
            confirmed_artifact["data"]["confirmed_commit"]
        );

        let update_body = "Synthetic Issue body from review";
        fs::write(&artifact_file, update_body).unwrap();
        let update_request = id(31);
        authorize(
            &update_request,
            "issue.update",
            json!([
                1,
                "issue.update",
                workspace,
                area,
                second,
                actor,
                revision,
                [null, hash(update_body.as_bytes()), null, null, null]
            ]),
            json!({"area_id": area, "issue_id": second, "expected_issue_revision": revision}),
        );
        let issue_match = format!("{second}={revision}");
        let update = [
            "issue",
            "update",
            &second,
            "--area",
            &area,
            "--file",
            file,
            "--actor",
            actor,
            "--request-id",
            &update_request,
            "--if-match",
            &issue_match,
            "--evidence-file",
            evidence,
        ];
        let workspace_path = root.to_str().unwrap();
        let explicit_update = [
            ["--workspace", workspace_path].as_slice(),
            &update,
            &endpoint,
        ]
        .concat();
        let before_denial = storage_state(&mut connection);
        let inline = [
            &update[..update.len() - 2],
            &["--decision", "allow", "--review-id", "forbidden"],
        ]
        .concat();
        let explicit_inline = [
            ["--workspace", workspace_path].as_slice(),
            &inline,
            &endpoint,
        ]
        .concat();
        run(agent, &inline, 6);
        run(agent, &explicit_inline, 6);
        for original in [&update[..], &explicit_update] {
            let retired = run(&["--agent", "--agent-role", "overlord"], original, 2);
            assert_eq!(retired["error"]["code"], "INVALID_ARGUMENT");
        }
        let denied_registered = invoke(&[agent, &inline].concat());
        assert_eq!(denied_registered.status.code(), Some(6));
        assert_eq!(
            serde_json::from_slice::<Value>(&denied_registered.stdout).unwrap()["error"]["code"],
            "UNAUTHORIZED"
        );
        let denied_explicit = invoke(&[agent, &explicit_inline].concat());
        assert_eq!(denied_explicit.status.code(), Some(6));
        assert!(denied_explicit.stdout.is_empty());
        assert!(
            std::str::from_utf8(&denied_explicit.stderr)
                .unwrap()
                .contains("unavailable")
        );

        assert_eq!(storage_state(&mut connection), before_denial);
        let confirmed = run(agent, &update, 0);
        assert_eq!(confirmed["data"]["outcome"], "confirmed");
        let after_write = storage_state(&mut connection);
        let receipt = stored_receipt(&mut connection, &update_request);
        let replay = run(agent, &explicit_update, 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        assert_eq!(
            replay["data"]["confirmed_commit"],
            confirmed["data"]["confirmed_commit"]
        );
        assert_eq!(run(operator, &explicit_update, 0)["data"], replay["data"]);

        let marker = state.join("pending-request.json");
        record_intent(&state, &json!({"fixture": "must be preserved"}));
        let marker_bytes = fs::read(&marker).unwrap();
        run(agent, &inline, 6);
        run(agent, &explicit_inline, 6);
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        fs::remove_file(&marker).unwrap();
        assert_eq!(stored_receipt(&mut connection, &update_request), receipt);
        assert_eq!(storage_state(&mut connection), after_write);

        let project_request = id(32);
        let project_name = "Synthetic agent project";
        authorize(
            &project_request,
            "project.create",
            json!([1, "project.create", workspace, actor, project_name]),
            json!({}),
        );
        let create = [
            "project",
            "create",
            "--name",
            project_name,
            "--actor",
            actor,
            "--request-id",
            &project_request,
            "--evidence-file",
            evidence,
        ];
        run(
            agent,
            &[
                &create[..create.len() - 2],
                &["--decision", "allow", "--review-id", "forbidden"],
            ]
            .concat(),
            6,
        );
        assert_eq!(storage_state(&mut connection), after_write);
        let project_result = run(agent, &create, 0);
        assert_eq!(project_result["data"]["outcome"], "confirmed");
        let new_project = project_result["data"]["result"]["project_id"]
            .as_str()
            .unwrap();
        let project_rev = project_result["data"]["result"]["project_revision"]
            .as_str()
            .unwrap();
        let issue_rev = confirmed["data"]["result"]["issue_revision"]
            .as_str()
            .unwrap();
        let membership = json!({"project_id": new_project, "issue_id": second, "area_id": area, "expected_project_revision": project_rev, "expected_issue_revision": issue_rev});
        let membership_request = id(33);
        authorize(
            &membership_request,
            "project.add-issue",
            json!([
                1,
                "project.add-issue",
                workspace,
                actor,
                new_project,
                second,
                area,
                project_rev,
                issue_rev
            ]),
            json!({"membership": membership}),
        );
        let project_match = format!("{new_project}={project_rev}");
        let issue_match = format!("{second}={issue_rev}");
        let add = [
            "project",
            "add-issue",
            new_project,
            &second,
            "--area",
            &area,
            "--if-match",
            &project_match,
            "--if-match",
            &issue_match,
            "--actor",
            actor,
            "--request-id",
            &membership_request,
            "--evidence-file",
            evidence,
        ];
        let before_add = storage_state(&mut connection);
        run(
            agent,
            &[
                &add[..add.len() - 2],
                &["--decision", "allow", "--review-id", "forbidden"],
            ]
            .concat(),
            6,
        );
        assert_eq!(storage_state(&mut connection), before_add);
        assert_eq!(run(agent, &add, 0)["data"]["outcome"], "confirmed");

        let release_request = id(35);
        let release = [
            "issue",
            "release",
            &issue,
            "--holder",
            "fixture-holder",
            "--claim",
            &claim,
            "--stop-evidence",
            "fixture-stop",
            "--stop-source-ref",
            "fixture-observer",
            "--stopped-at",
            &fixture_timestamp(fixture_now()),
            "--reason",
            "Stopped",
            "--if-match",
            &format!("{issue}={revision}"),
            "--actor",
            "fixture-holder",
            "--request-id",
            &release_request,
        ];
        let before_release = storage_state(&mut connection);
        let without_stop = [&release[..9], &release[13..]].concat();
        assert_eq!(
            run(agent, &without_stop, 2)["error"]["code"],
            "INVALID_ARGUMENT"
        );
        assert_eq!(storage_state(&mut connection), before_release);
        assert_eq!(run(agent, &release, 0)["data"]["outcome"], "confirmed");
        assert_eq!(
            stored_receipt(&mut connection, &release_request).0,
            "issue.release"
        );
        assert_eq!(
            fs::read_to_string(&settings).unwrap(),
            selection.to_string()
        );
        assert!(!marker.exists());
    });
    let stop = lifecycle(&["stop"]);
    if !stop.status.success() {
        eprintln!(
            "Verified stop failed. Preserving fixture at {}",
            fixture.root.display()
        );
        std::mem::forget(fixture);
        panic!("{}", String::from_utf8_lossy(&stop.stdout));
    }
    if let Err(error) = checks {
        std::panic::resume_unwind(error);
    }
}
