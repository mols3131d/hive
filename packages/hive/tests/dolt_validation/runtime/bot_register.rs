use super::*;
use serde_json::json;

const ACTOR: &str = "fixture-queen-registrar";
const NAME: &str = "Synthetic Queen";
const SOUL: &str = "synthetic private Soul body";

#[test]
#[ignore = "requires pinned Dolt and Git, local TCP and Linux pidfds"]
fn bot_register_checks_soul_and_confirms_replays_and_recovers() {
    let listener = TcpListener::bind((HOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let workspace_id = id(1);
    let retired = id(3);
    let fixture = Fixture::initialize(&format!(
        "{}\nINSERT INTO bots VALUES ('{retired}', 'retired', 'Retired', '{retired}', '2026-01-01');",
        empty_seed_sql(CASE_INSENSITIVE),
    ));
    let workspace = fixture.root.join("workspace");
    let state_home = fixture.root.join("state");
    let state = state_home.join("hive/v2/workspaces").join(&workspace_id);
    register_fixture(&fixture, &workspace, &state);
    let assets = workspace.join("assets");
    fs::create_dir(&assets).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .env_clear()
            .env("PATH", &path)
            .env("HOME", fixture.root.join("home"))
            .current_dir(&assets)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let write_soul = |slug: &str, bytes: &[u8]| {
        let dir = assets.join("bots").join(slug);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SOUL.md"), bytes).unwrap();
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "Initial fixture assets"]);
    let old = git(&["rev-parse", "HEAD"]);
    let alpha = format!(
        "---\nworkspace_id: {workspace_id}\nslug: alpha\ndisplay_name: {NAME}\nrole: queen\n---\n{SOUL}\n"
    );
    write_soul("alpha", alpha.as_bytes());
    write_soul("beta", SOUL.as_bytes());
    write_soul("fresh", SOUL.as_bytes());
    write_soul("retired", SOUL.as_bytes());
    write_soul("malformed", b"---\nrole: queen\n");
    write_soul("mismatch", b"---\nrole: drone\n---\nSynthetic\n");
    write_soul("bad-utf8", &[0xff]);
    write_soul("oversize", &vec![b'a'; 128 * 1024 + 1]);
    fs::create_dir_all(assets.join("bots/linked")).unwrap();
    std::os::unix::fs::symlink("../alpha/SOUL.md", assets.join("bots/linked/SOUL.md")).unwrap();
    fs::write(assets.join("bots/alpha/README.md"), [0xff]).unwrap();
    fs::write(
        assets.join("bots/alpha/AGENTS.md"),
        b"synthetic management text",
    )
    .unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "Reviewed fixture assets"]);
    let asset = git(&["rev-parse", "HEAD"]);
    let index = fs::read(assets.join(".git/index")).unwrap();

    let work_root = fixture.root.join("work-root");
    let settings = work_root.join(".local/hive/hive.yml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let settings_bytes = json!({
        "version": 1, "work_root": work_root, "workspace": workspace, "workspace_id": workspace_id,
        "area_id": id(90), "project_id": id(91),
    })
    .to_string();
    fs::write(&settings, &settings_bytes).unwrap();
    let binary = std::env::var_os("HIVE_RUNTIME_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into());
    let command = || {
        let mut command = Command::new(&binary);
        command
            .env_clear()
            .env("PATH", &path)
            .env("HOME", fixture.root.join("home"))
            .env("TMPDIR", &fixture.root)
            .env("XDG_STATE_HOME", &state_home)
            .current_dir(&fixture.root)
            .arg("--json");
        command
    };
    let invoke = |args: &[&str]| {
        let mut cli = command();
        if !args.contains(&"--work-root") {
            cli.arg("--workspace").arg(&workspace);
        } else {
            cli.current_dir(&work_root);
        }
        cli.args(args).output().unwrap()
    };
    let run = |args: &[&str], exit| {
        let out = invoke(args);
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(exit), "{report}");
        let response = report.to_string() + &String::from_utf8_lossy(&out.stderr);
        for private in [
            SOUL,
            "synthetic management text",
            "fixture-registration-approval",
            "fixture-retirement-approval",
        ] {
            assert!(!response.contains(private));
        }
        if exit != 0 && state.join("server.json").exists() {
            let launch = state.join(format!("run-{}", launch_nonce(&state)));
            for name in ["reader-password", "writer-password"] {
                let secret = fs::read_to_string(launch.join(name)).unwrap();
                assert!(
                    !response.contains(secret.trim()),
                    "Rejection exposed a runtime secret"
                );
            }
        }
        report
    };
    drop(listener);
    let dolt = fixture.dolt.to_str().unwrap();
    let start = ["workspace", "start", "--dolt-bin", dolt, "--port", &port];
    run(&start, 0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let evidence_path = fixture.root.join("register-evidence.json");
        let register = |request: &str, slug: &str, revision: &str, case: &str, exit| {
            let now = fixture_now();
            let mut evidence = register_evidence(&workspace_id, request, slug, revision, now);
            match case {
                "fingerprint" => evidence["fingerprint"] = json!("0".repeat(64)),
                "actor" => evidence["actor_ref"] = json!("different-actor"),
                "expired" | "configured-expired" => {
                    evidence["expires_at"] = json!(fixture_timestamp(now))
                }
                "asset" => evidence["asset_revision"] = json!(old),
                _ => {}
            }
            fs::write(
                &evidence_path,
                json!({"decision": "allow", "evidence": evidence}).to_string(),
            )
            .unwrap();
            let mut args = vec![
                "bot",
                "register",
                "--workspace-id",
                &workspace_id,
                "--database",
                "db",
                "--port",
                &port,
                "--slug",
                slug,
                "--name",
                NAME,
                "--asset-revision",
                revision,
                "--actor",
                ACTOR,
                "--request-id",
                request,
                "--evidence-file",
                evidence_path.to_str().unwrap(),
            ];
            if case.starts_with("configured") {
                args.drain(2..8);
                args.extend([
                    "--work-root",
                    work_root.to_str().unwrap(),
                    "--database",
                    "db",
                ]);
            }
            if case == "role" {
                args.extend(["--role", "drone"]);
            }
            run(&args, exit)
        };

        let mut reader = connect_owned(&state, &port, "reader");
        let before = storage_state(&mut reader);
        let marker = state.join("pending-request.json");
        let first = id(50);
        let second = id(51);
        let failed = id(52);
        for case in ["fingerprint", "actor", "configured-expired", "asset"] {
            assert_eq!(
                register(&failed, "alpha", &asset, case, 7)["error"]["code"],
                "AUTHORITY_UNVERIFIED"
            );
        }
        assert_eq!(
            register(&failed, "Alpha", &asset, "", 2)["error"]["code"],
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            register(&failed, "alpha", &asset, "role", 2)["error"]["code"],
            "INVALID_ARGUMENT"
        );
        for (slug, exit, expected) in [
            ("missing", 3, "NOT_FOUND"),
            ("malformed", 4, "INVALID_RECORD"),
            ("mismatch", 4, "INVALID_RECORD"),
            ("bad-utf8", 4, "INVALID_RECORD"),
            ("oversize", 2, "INVALID_CONFIG"),
            ("linked", 2, "INVALID_CONFIG"),
            ("retired", 5, "ALREADY_EXISTS"),
        ] {
            assert_eq!(
                register(&failed, slug, &asset, "", exit)["error"]["code"],
                expected
            );
        }
        assert_eq!(
            register(&failed, "alpha", &old, "", 5)["error"]["code"],
            "STALE_REVISION"
        );
        write_soul("alpha", b"Dirty fixture");
        assert_eq!(
            register(&failed, "alpha", &asset, "", 5)["error"]["code"],
            "DIRTY_CONFLICT"
        );
        write_soul("alpha", alpha.as_bytes());
        assert_eq!(storage_state(&mut reader), before);
        assert!(!marker.exists());

        let first = (&first, register(&first, "alpha", &asset, "configured", 0));
        let second = (&second, register(&second, "beta", &asset, "", 0));
        for (slug, (_, report)) in [("alpha", &first), ("beta", &second)] {
            assert_eq!(report["command"], "bot register");
            assert_eq!(report["data"]["outcome"], "confirmed");
            let result = &report["data"]["result"];
            assert_eq!(
                report["context"]["scope"],
                json!({"bot_id": result["bot_id"]})
            );
            let bot = &result["bot"];
            assert_eq!(result["asset_revision"], asset);
            assert_eq!(bot["slug"], slug);
            assert_eq!(bot["role"], "queen");
            assert_eq!(bot["display_name"], NAME);
            assert_eq!(bot["status"], "active");
            assert_eq!(bot["id"], result["bot_id"]);
            assert_eq!(bot["revision"], result["bot_revision"]);
            for field in ["id", "revision"] {
                let value = bot[field].as_str().unwrap();
                assert_eq!(value.len(), 36);
                assert_eq!(&value[14..15], "7");
            }
        }
        assert_ne!(
            first.1["data"]["result"]["bot_id"],
            second.1["data"]["result"]["bot_id"]
        );
        let head = storage_state(&mut reader);
        assert_eq!(head.0, second.1["data"]["confirmed_commit"]);
        assert_eq!(
            reader
                .query_first::<u64, _>("SELECT COUNT(*) FROM bots")
                .unwrap(),
            Some(3)
        );
        assert_eq!(
            reader
                .query_first::<u64, _>("SELECT COUNT(*) FROM operation_receipts")
                .unwrap(),
            Some(2)
        );
        assert_eq!(
            register(&failed, "alpha", &asset, "", 5)["error"]["code"],
            "ALREADY_EXISTS"
        );
        assert_eq!(
            register(first.0, "alpha", &old, "", 5)["error"]["code"],
            "REQUEST_CONFLICT"
        );

        let bot = first.1["data"]["result"]["bot_id"].as_str().unwrap();
        let show = ["bot", "show", bot, "--asset-commit", &asset];
        let via_settings = ["--work-root", work_root.to_str().unwrap()];
        let configured_show = [&show[..], &via_settings].concat();
        let shown = invoke(&configured_show);
        let shown_report: Value = serde_json::from_slice(&shown.stdout).unwrap();
        assert!(shown.status.success(), "{shown_report}");
        assert_eq!(shown_report["data"]["soul"]["body"], format!("{SOUL}\n"));

        let missing_soul = ["bot", "show", bot, "--asset-commit", &old];
        assert_eq!(
            run(&[&missing_soul[..], &via_settings].concat(), 3)["error"]["code"],
            "NOT_FOUND"
        );
        let copy =
            Fixture::initialize(&empty_seed_sql(CASE_INSENSITIVE).replace(&workspace_id, &id(92)));
        let copy_root = copy.root.join("workspace");
        let copy_id = id(92);
        let copy_state = state_home.join("hive/v2/workspaces").join(&copy_id);
        register_fixture_with_id(&copy, &copy_root, &copy_state, &copy_id);
        let copy_assets = copy_root.join("assets");
        fs::create_dir(&copy_assets).unwrap();
        let copy_git = |args: &[&str]| {
            let out = Command::new("git")
                .env_clear()
                .env("PATH", &path)
                .env("HOME", copy.root.join("home"))
                .current_dir(&copy_assets)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{:?}", out.stderr);
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        copy_git(&["init", "-q"]);
        let copy_soul_body = "another synthetic private Soul body";
        let copy_soul = copy_assets.join("bots/fixture/SOUL.md");
        fs::create_dir_all(copy_soul.parent().unwrap()).unwrap();
        fs::write(&copy_soul, copy_soul_body).unwrap();
        copy_git(&["add", "."]);
        copy_git(&["commit", "-qm", "Another workspace's assets"]);
        let copy_work_root = copy.root.join("work-root");
        let copy_settings = copy_work_root.join(".local/hive/hive.yml");
        fs::create_dir_all(copy_settings.parent().unwrap()).unwrap();
        fs::write(
            &copy_settings,
            json!({
                "version": 1, "work_root": copy_work_root, "workspace": copy_root,
                "workspace_id": copy_id, "area_id": id(90), "project_id": id(91),
            })
            .to_string(),
        )
        .unwrap();
        let copy_asset = copy_git(&["rev-parse", "HEAD"]);
        let copy_listener = TcpListener::bind((HOST, 0)).unwrap();
        let copy_port = copy_listener.local_addr().unwrap().port().to_string();
        drop(copy_listener);
        let copy_cli = |args: &[&str]| {
            command()
                .arg("--workspace")
                .arg(&copy_root)
                .args(args)
                .output()
                .unwrap()
        };
        let started = copy_cli(&[
            "workspace",
            "start",
            "--dolt-bin",
            dolt,
            "--port",
            &copy_port,
        ]);
        assert!(
            started.status.success(),
            "{}",
            String::from_utf8_lossy(&started.stdout)
        );
        let copy_checks = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut copy_reader = connect_owned(&copy_state, &copy_port, "reader");
            let copy_before = storage_state(&mut copy_reader);
            // Both runtimes are live. The new request and its approval target the
            // selected workspace, but the explicit port belongs to the other launch.
            let request = id(56);
            let evidence =
                register_evidence(&workspace_id, &request, "fresh", &asset, fixture_now());
            let decision = json!({"decision": "allow", "evidence": evidence}).to_string();
            fs::write(&evidence_path, &decision).unwrap();
            for connection in [&mut reader, &mut copy_reader] {
                let existing: Option<String> = connection
                    .exec_first(
                        "SELECT request_id FROM operation_receipts WHERE request_id = ?",
                        (&request,),
                    )
                    .unwrap();
                assert!(existing.is_none());
            }

            let files = [
                assets.join(".git/index"),
                assets.join("bots/fresh/SOUL.md"),
                copy_assets.join(".git/index"),
                copy_soul.clone(),
                settings.clone(),
                copy_settings.clone(),
                evidence_path.clone(),
            ];
            let file_state = || files.each_ref().map(|file| fs::read(file).unwrap());
            let before_files = file_state();
            let before_git = [
                git(&["rev-parse", "HEAD"]),
                copy_git(&["rev-parse", "HEAD"]),
            ];
            let before_db = [storage_state(&mut reader), storage_state(&mut copy_reader)];
            let output = invoke(&[
                "bot",
                "register",
                "--work-root",
                work_root.to_str().unwrap(),
                "--port",
                &copy_port,
                "--slug",
                "fresh",
                "--name",
                NAME,
                "--asset-revision",
                &asset,
                "--actor",
                ACTOR,
                "--request-id",
                &request,
                "--evidence-file",
                evidence_path.to_str().unwrap(),
            ]);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let assert_private = |value: &str| {
                assert!(!value.is_empty());
                assert!(
                    !stdout.contains(value) && !stderr.contains(value),
                    "Rejection exposed private fixture data"
                );
            };
            for state_root in [&state, &copy_state] {
                for role in ["reader", "writer"] {
                    let (user, password) = fixture_credentials(state_root, role);
                    assert_private(&user);
                    assert_private(password.trim());
                }
                assert!(!state_root.join("pending-request.json").exists());
            }
            for private in [
                SOUL,
                copy_soul_body,
                &decision,
                evidence["authorization_ref"].as_str().unwrap(),
                evidence["evidence_id"].as_str().unwrap(),
                evidence["fingerprint"].as_str().unwrap(),
                evidence["source_ref"].as_str().unwrap(),
                evidence["issuer_ref"].as_str().unwrap(),
            ] {
                assert_private(private);
            }
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(7), "{report}");
            assert_eq!(report["command"], "bot register");
            assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");
            assert!(
                report["error"]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("The explicit target differs from the owned Dolt endpoint."),
                "{report}"
            );
            assert_eq!(
                [storage_state(&mut reader), storage_state(&mut copy_reader)],
                before_db
            );
            assert_eq!(
                [
                    git(&["rev-parse", "HEAD"]),
                    copy_git(&["rev-parse", "HEAD"])
                ],
                before_git
            );
            assert!(
                file_state() == before_files,
                "Rejection changed a fixture file"
            );

            let wrong_endpoint = [&configured_show[..], &["--port", &copy_port]].concat();
            assert_eq!(
                run(&wrong_endpoint, 7)["error"]["code"],
                "AUTHORITY_UNVERIFIED"
            );
            let wrong_workspace = [
                &configured_show[..],
                &[
                    "--workspace",
                    copy_root.to_str().unwrap(),
                    "--workspace-id",
                    &workspace_id,
                ],
            ]
            .concat();
            assert_eq!(
                run(&wrong_workspace, 7)["error"]["code"],
                "AUTHORITY_UNVERIFIED"
            );
            let foreign_pin = ["bot", "show", bot, "--asset-commit", &copy_asset];
            let output = invoke(&[&foreign_pin[..], &via_settings].concat());
            let error: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(!output.status.success() && error["ok"] == false);
            assert!(!String::from_utf8_lossy(&output.stdout).contains(SOUL));
            assert!(output.stderr.is_empty());
            assert_eq!(copy_git(&["rev-parse", "HEAD"]), copy_asset);
            assert!(copy_git(&["--no-optional-locks", "status", "--porcelain"]).is_empty());
            assert_eq!(storage_state(&mut copy_reader), copy_before);
            assert_eq!(storage_state(&mut reader), head);
        }));
        let stopped = copy_cli(&["workspace", "stop"]);
        if !stopped.status.success() {
            std::mem::forget(copy);
            panic!("Could not stop the second checked runtime");
        }
        copy_checks.unwrap();

        // The selected Git tree is still byte-for-byte unmodified by Hive.
        assert_eq!(git(&["rev-parse", "HEAD"]), asset);
        assert_eq!(fs::read(assets.join(".git/index")).unwrap(), index);
        assert!(git(&["--no-optional-locks", "status", "--porcelain"]).is_empty());

        // Read the reviewed historical object independently of current asset HEAD.
        write_soul("alpha", b"New synthetic body");
        git(&["add", "bots/alpha/SOUL.md"]);
        git(&["commit", "-qm", "Advance the synthetic asset HEAD"]);
        let historical = invoke(&configured_show);
        assert!(historical.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&historical.stdout).unwrap()["data"],
            shown_report["data"]
        );
        assert_eq!(fs::read(&settings).unwrap(), settings_bytes.as_bytes());

        let changed_head = git(&["rev-parse", "HEAD"]);
        let changed_index = fs::read(assets.join(".git/index")).unwrap();
        drop(reader);
        run(&["workspace", "stop"], 0);
        assert_eq!(
            run(&configured_show, 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        let restarted_listener = TcpListener::bind((HOST, 0)).unwrap();
        let restarted_port = restarted_listener.local_addr().unwrap().port().to_string();
        assert_ne!(restarted_port, port);
        drop(restarted_listener);
        run(
            &[
                "workspace",
                "start",
                "--dolt-bin",
                dolt,
                "--port",
                &restarted_port,
            ],
            0,
        );
        let stale_endpoint = [&configured_show[..], &["--port", &port]].concat();
        assert_eq!(
            run(&stale_endpoint, 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        let reconnected = invoke(&configured_show);
        assert!(reconnected.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&reconnected.stdout).unwrap()["data"],
            shown_report["data"]
        );
        assert_eq!(
            storage_state(&mut connect_owned(&state, &restarted_port, "reader")),
            head
        );
        assert_eq!(git(&["rev-parse", "HEAD"]), changed_head);
        assert_eq!(fs::read(assets.join(".git/index")).unwrap(), changed_index);
        assert_eq!(
            fs::read(assets.join("bots/alpha/SOUL.md")).unwrap(),
            b"New synthetic body"
        );
        run(&["workspace", "stop"], 0);
        run(&start, 0);
        let mut reader = connect_owned(&state, &port, "reader");

        let mut writer = connect_owned(&state, &port, "writer");
        let grants: Vec<String> = writer.query("SELECT PRIVILEGE_TYPE FROM information_schema.TABLE_PRIVILEGES WHERE TABLE_SCHEMA='db' AND TABLE_NAME='bots'").unwrap();
        assert_eq!(
            grants
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            ["INSERT".to_owned(), "UPDATE".to_owned()].into()
        );
        let session = writer
            .query_first::<u64, _>("SELECT CONNECTION_ID()")
            .unwrap()
            .unwrap();
        drop(writer);
        let receipt: (String, String, String, String, String, String, String, String) = reader.exec_first(
            "SELECT kind, actor_ref, fingerprint, authorization_ref, base_commit,
                    DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ'), workflow_evidence_json, result_json
             FROM operation_receipts WHERE request_id = ?",
            (second.0,),
        ).unwrap().unwrap();
        for payload in [&receipt.6, &receipt.7] {
            assert!(!payload.contains(SOUL));
            let json: Value = serde_json::from_str(payload).unwrap();
            assert_eq!(json["asset_revision"], asset);
        }
        drop(reader);

        // Historical verification works even when the Git repository is unavailable.
        fs::rename(&assets, workspace.join("assets-unavailable")).unwrap();
        let replay = register(first.0, "alpha", &asset, "", 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        assert_eq!(replay["context"]["scope"], first.1["context"]["scope"]);
        assert_eq!(replay["data"]["result"], first.1["data"]["result"]);
        assert_eq!(replay["context"]["db_commit"], head.0);
        assert_eq!(
            replay["data"]["confirmed_commit"],
            first.1["data"]["confirmed_commit"]
        );
        assert_eq!(
            register(first.0, "alpha", &asset, "expired", 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );

        let mut intent = json!({
            "version": 4, "kind": "bot.register", "workspace_id": workspace_id,
            "launch_nonce": launch_nonce(&state), "session_id": session, "request_id": second.0,
            "base_commit": receipt.4, "fingerprint": receipt.2,
            "bot_id": second.1["data"]["result"]["bot_id"],
            "receipt_digest": hash(json!(receipt).to_string().as_bytes()),
        });
        let record = |intent: &Value| {
            fs::write(&marker, intent.to_string()).unwrap();
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
        };
        record(&intent);
        assert_eq!(
            register(second.0, "beta", &asset, "", 0)["data"]["outcome"],
            "replayed"
        );
        assert!(!marker.exists());

        let stop_and_recover = |outcome| {
            assert_eq!(
                run(&["workspace", "stop"], 0)["data"]["pending_request"],
                "recorded"
            );
            assert_eq!(run(&start, 7)["error"]["code"], "AUTHORITY_UNVERIFIED");
            assert_eq!(
                run(&["workspace", "recover", "--dolt-bin", dolt], 0)["data"]["outcome"],
                outcome
            );
            assert!(!marker.exists() && !state.join("stopped-request.json").exists());
            run(&start, 0);
            assert_eq!(
                storage_state(&mut connect_owned(&state, &port, "reader")),
                head
            );
        };
        record(&intent);
        stop_and_recover("confirmed");

        let mut prior = connect_owned(&state, &port, "writer");
        intent["launch_nonce"] = json!(launch_nonce(&state));
        intent["session_id"] = json!(
            prior
                .query_first::<u64, _>("SELECT CONNECTION_ID()")
                .unwrap()
                .unwrap()
        );
        intent["request_id"] = json!(failed);
        intent["base_commit"] = json!(head.0);
        intent["bot_id"] = json!(id(53));
        prior.query_drop("START TRANSACTION").unwrap();
        prior
            .exec_drop(
                "INSERT INTO bots VALUES (?, 'rolled-back', 'Fixture', ?, NULL)",
                (id(53), id(54)),
            )
            .unwrap();
        record(&intent);
        assert_eq!(
            register(first.0, "alpha", &asset, "", 8)["error"]["code"],
            "COMMIT_UNCERTAIN"
        );
        drop(prior);
        stop_and_recover("rolled_back");
        assert_eq!(
            connect_owned(&state, &port, "reader")
                .query_first::<u64, _>("SELECT COUNT(*) FROM bots")
                .unwrap(),
            Some(3)
        );

        let now = fixture_now();
        let actor = "fixture-retirement-actor";
        let source = "fixture-reconciled-execution";
        let observed = fixture_timestamp(now - time::Duration::minutes(2));
        let bot_revision = first.1["data"]["result"]["bot_revision"].as_str().unwrap();
        let retire_request = id(57);
        let retirement_fp = hash(
            json!([
                1,
                "bot.retire",
                workspace_id,
                actor,
                bot,
                bot_revision,
                head.0,
                true,
                source,
                observed
            ])
            .to_string()
            .as_bytes(),
        );
        let decision = json!({
            "version": 1, "operation": "bot.retire", "workspace_id": workspace_id,
            "request_id": retire_request, "fingerprint": retirement_fp, "actor_ref": actor,
            "expected_bot_revision": bot_revision,
            "execution": {"bot_id": bot, "db_commit": head.0, "reconciled": true,
                "source_ref": source, "observed_at": observed},
            "authorization_ref": "fixture-retirement-approval", "evidence_id": "fixture-review",
            "revision": "1", "source_ref": "fixture-source", "issuer_ref": "fixture-issuer",
            "reviewer_ref": "fixture-reviewer",
            "reviewed_at": fixture_timestamp(now - time::Duration::minutes(1)),
            "valid_from": fixture_timestamp(now - time::Duration::hours(1)),
            "expires_at": fixture_timestamp(now + time::Duration::hours(1)),
            "withdrawn": false
        });
        let retire = [
            "bot",
            "retire",
            bot,
            "--if-match",
            bot_revision,
            "--actor",
            actor,
            "--request-id",
            &retire_request,
            "--evidence-file",
            evidence_path.to_str().unwrap(),
        ];
        let configured_retire = [&retire[..], &via_settings].concat();
        fs::write(
            &evidence_path,
            json!({"decision":"deny", "evidence": decision}).to_string(),
        )
        .unwrap();
        assert_eq!(
            run(&configured_retire, 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        assert_eq!(
            storage_state(&mut connect_owned(&state, &port, "reader")),
            head
        );
        fs::write(
            &evidence_path,
            json!({"decision":"allow", "evidence": decision}).to_string(),
        )
        .unwrap();
        let confirmed = run(&configured_retire, 0);
        assert_eq!(confirmed["data"]["outcome"], "confirmed");
        assert_eq!(confirmed["data"]["result"]["bot"]["status"], "retired");
        let retired_head = storage_state(&mut connect_owned(&state, &port, "reader"));
        let explicit_target = [
            "--workspace-id",
            &workspace_id,
            "--database",
            "db",
            "--port",
            &port,
        ];
        let replay = run(&[&retire[..], &explicit_target].concat(), 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        for field in ["request_id", "base_commit", "confirmed_commit", "result"] {
            assert_eq!(replay["data"][field], confirmed["data"][field]);
        }
        assert_eq!(
            storage_state(&mut connect_owned(&state, &port, "reader")),
            retired_head
        );
        assert_eq!(fs::read(&settings).unwrap(), settings_bytes.as_bytes());
    }));
    if state.join("server.json").exists() {
        let stop = invoke(&["workspace", "stop"]);
        if !stop.status.success() {
            let path = fixture.root.display().to_string();
            std::mem::forget(fixture);
            panic!("Verified fixture stop failed; preserved the disposable store at {path}");
        }
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

fn register_evidence(
    workspace_id: &str,
    request: &str,
    slug: &str,
    revision: &str,
    now: time::OffsetDateTime,
) -> Value {
    let fp = hash(
        json!([1, "bot.register", workspace_id, ACTOR, slug, NAME, revision])
            .to_string()
            .as_bytes(),
    );
    json!({
        "version": 1, "operation": "bot.register", "workspace_id": workspace_id,
        "request_id": request, "fingerprint": fp, "actor_ref": ACTOR,
        "asset_revision": revision, "authorization_ref": "fixture-registration-approval",
        "evidence_id": "fixture-evidence", "revision": "r1",
        "source_ref": "fixture-source", "issuer_ref": "fixture-issuer",
        "valid_from": fixture_timestamp(now - time::Duration::hours(1)),
        "expires_at": fixture_timestamp(now + time::Duration::hours(1)),
        "withdrawn": false,
    })
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
