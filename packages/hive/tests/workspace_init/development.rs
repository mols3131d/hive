use super::*;
use first_ready::Request;
use project_slug::{init, with_launch, with_running};

#[test]
fn development_probe_and_boundaries_without_an_installation() {
    let fixture = Fixture::new();
    let hive = |dev: bool| {
        let mut command = fixture.hive();
        command.env_clear();
        if dev {
            command.env("HIVE_DEV", "1");
        }
        command
    };
    for dev in [false, true] {
        let probe = hive(dev).args(["dev", "capability"]).output().unwrap();
        assert!(probe.status.success());
        assert!(probe.stderr.is_empty());
        assert_eq!(probe.stdout, b"hive-dev/2\n");
    }
    let run = |dev, args: &[&str], status| {
        response(
            hive(dev)
                .env("HOME", &fixture.0)
                .arg("--json")
                .args(args)
                .output()
                .unwrap(),
            status,
        )
    };
    let outside = fixture.dir("ordinary");
    let inside = fixture.0.join(".local/share/hive-dev/test");
    fs::create_dir_all(&inside).unwrap();
    let before = tree(&fixture.0);
    for reserved in ["drafts", "drafts/nested", "v2", "v2/nested"] {
        let target = inside.parent().unwrap().join(reserved);
        assert_eq!(
            run(true, &["workspace", "init", "--target", path(&target)], 2)["error"]["code"],
            "INVALID_CONFIG"
        );
    }
    for (dev, other) in [(true, &outside), (false, &inside)] {
        for args in [
            ["workspace", "init", "--target", path(other)],
            ["workspace", "doctor", "--target", path(other)],
            ["workspace", "status", "--workspace", path(other)],
        ] {
            assert_eq!(run(dev, &args, 2)["error"]["code"], "INVALID_CONFIG");
        }
    }
    run(
        true,
        &[
            "workspace",
            "status",
            "--workspace",
            ".local/share/hive-dev/../../../ordinary",
        ],
        2,
    );
    run(true, &["upgrade", "--use-standard-build"], 6);
    run(true, &["sync", "status", "--workspace-id", REQUEST], 6);
    run(true, &["config", "setup"], 2);
    run(
        false,
        &["dev", "import", "--source", "snapshot", "--target", "test"],
        6,
    );
    run(
        true,
        &[
            "--agent", "dev", "import", "--source", "snapshot", "--target", "test",
        ],
        6,
    );
    assert_eq!(tree(&fixture.0), before);
}

#[test]
fn legacy_layout_blocks_changes_before_staging_or_tool_discovery() {
    for namespace in ["hive", "hive-dev"] {
        for base in ["config", "data", "state", "runtime"] {
            let fixture = Fixture::new();
            let root = &fixture.0;
            let old = root.join(base).join(namespace).join("v2");
            fs::create_dir_all(&old).unwrap();
            let target = root.join("data").join(namespace).join("userdata");
            fs::create_dir_all(&target).unwrap();
            let workspace = path(&target);
            let before = tree(root);
            let check = |args: &[&str]| {
                let output = fixture
                    .hive()
                    .env_clear()
                    .env("HOME", root)
                    .env("HIVE_DEV", if namespace == "hive-dev" { "1" } else { "0" })
                    .env("XDG_CONFIG_HOME", root.join("config"))
                    .env("XDG_DATA_HOME", root.join("data"))
                    .env("XDG_STATE_HOME", root.join("state"))
                    .env("XDG_RUNTIME_DIR", root.join("runtime"))
                    .arg("--json")
                    .args(args)
                    .output()
                    .unwrap();
                let error = response(output, 2);
                assert_eq!(error["error"]["code"], "INVALID_CONFIG");
                assert!(error["error"]["message"].as_str().unwrap().contains("v2"));
            };
            check(&["workspace", "init", "--target", workspace]);
            check(&[
                "workspace",
                "init",
                "--target",
                workspace,
                "--register-runtime",
            ]);
            check(&[
                "backup", "restore", "--source", "snapshot", "--target", workspace,
            ]);
            if namespace == "hive-dev" {
                check(&[
                    "dev", "import", "--source", "snapshot", "--target", workspace,
                ]);
            }
            assert_eq!(tree(root), before);
        }
    }
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn mixed_layout_only_stops_the_verified_new_server_and_never_replaces_a_lock() {
    for namespace in ["hive", "hive-dev"] {
        let mut device = Device::new("external");
        device.development = namespace == "hive-dev";
        let root = &device.fixture.0;
        let workspace = root.join("data").join(namespace).join("userdata");
        fs::create_dir_all(&workspace).unwrap();
        let state_home = root.join("state");
        fs::set_permissions(&state_home, fs::Permissions::from_mode(0o755)).unwrap();
        let id = init(&device, &workspace);
        assert_eq!(state_home.metadata().unwrap().mode() & 0o777, 0o755);
        let state = state_home.join(namespace);
        assert_eq!(state.metadata().unwrap().mode() & 0o777, 0o700);
        let current = state.join("workspaces").join(&id);
        let old = state.join("v2/workspaces").join(&id);
        let lock = current.join("lock");
        let inode = lock.metadata().unwrap().ino();
        let old_lock = with_running(&device, &workspace, |_| {
            fs::create_dir_all(&old).unwrap();
            let held = fs::File::create(old.join("lock")).unwrap();
            held.try_lock().unwrap();
            fs::write(old.join("active-root.json"), b"partial").unwrap();
            device.error(
                &device.repo,
                &["area", "list", "--workspace", path(&workspace)],
                2,
                "INVALID_CONFIG",
            );
            held
        });
        assert!(!current.join("server.json").exists());
        assert_eq!(lock.metadata().unwrap().ino(), inode);
        assert_eq!(
            old_lock.metadata().unwrap().ino(),
            old.join("lock").metadata().unwrap().ino()
        );
        assert_eq!(fs::read(old.join("active-root.json")).unwrap(), b"partial");
        let before = tree(&state);
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
            .to_string();
        let start = [
            "workspace",
            "start",
            "--workspace",
            path(&workspace),
            "--dolt-bin",
            path(&device.dolt),
            "--port",
            &port,
        ];
        device.error(&device.repo, &start, 2, "INVALID_CONFIG");
        assert_eq!(tree(&state), before);
        drop(old_lock);
        fs::rename(state.join("v2"), root.join("old")).unwrap();
        let held = fs::File::open(&lock).unwrap();
        held.try_lock().unwrap();
        fs::remove_file(&lock).unwrap();
        device.error(&device.repo, &start, 7, "AUTHORITY_UNVERIFIED");
        assert!(!lock.exists());
    }
}

#[test]
#[ignore = "requires pinned Dolt and native Git"]
fn development_init_and_config_select_only_development_roots() {
    let mut dev = Device::new("external");
    dev.development = true;
    let root = &dev.fixture.0;
    let data = root.join("data/hive-dev/work");
    fs::create_dir_all(&data).unwrap();
    let id = init(&dev, &data);
    assert!(
        root.join("state/hive-dev/workspaces")
            .join(id)
            .join("active-root.json")
            .is_file()
    );
    assert!(!root.join("state/hive").exists());
    let config = root.join("config/hive-dev");
    let regular = root.join("config/hive");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir(&regular).unwrap();
    fs::write(regular.join("config.yml"), "invalid").unwrap();
    let status = ["workspace", "status"];
    fs::write(
        config.join("config.yml"),
        json!({"version":1,"workspace":data}).to_string(),
    )
    .unwrap();
    assert_eq!(
        dev.hive(&dev.repo, &status, 0)["data"]["workspace_root"],
        path(&data)
    );
    fs::write(
        config.join("config.yml"),
        json!({"version":1,"workspace":root.join("ordinary")}).to_string(),
    )
    .unwrap();
    dev.error(&dev.repo, &status, 2, "INVALID_CONFIG");
    fs::write(
        config.join("config.yml"),
        json!({"version":1,"workspace":data}).to_string(),
    )
    .unwrap();
    assert_eq!(
        dev.hive(&dev.repo, &status, 0)["data"]["workspace_source"],
        "global"
    );
    let link = data.with_file_name("link");
    symlink(root.join("ordinary"), &link).unwrap();
    fs::create_dir(root.join("ordinary")).unwrap();
    dev.error(
        &dev.repo,
        &["workspace", "status", "--workspace", path(&link)],
        2,
        "INVALID_CONFIG",
    );
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn development_import_isolates_same_uuid_runtimes_and_work_root() {
    let regular = Device::new("external");
    let dev = Device {
        development: true,
        ..regular.clone()
    };
    let repo = &regular.repo;
    let root = &regular.fixture.0;
    let source = regular.fixture.dir("regular");
    let id = init(&regular, &source);
    regular.sql(
        &source,
        &WORKSPACE_SCOPE_SQL
            .replace("{area}", AREA)
            .replace("{project}", PROJECT)
            .replace("{revision}", REV),
    );
    regular.sql(&source, &format!(
        "INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at)
         VALUES ('{ISSUE}', 1, '{AREA}', 'Synthetic task', 'task', 'backlog', 'Criteria', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE workspace_counters SET next_value = 2 WHERE name = 'issue_number';
         CALL DOLT_COMMIT('-am','Seed transition','--author','Synthetic <fixture@example.invalid>');"
    ));
    let backup = root.join("snapshot");
    regular.hive(
        repo,
        &[
            "backup",
            "create",
            "--workspace",
            path(&source),
            "--destination",
            path(&backup),
        ],
        0,
    );
    let data = root.join("data/hive-dev");
    let copy = data.join("userdata");
    fs::create_dir_all(&data).unwrap();
    let import = |target: &Path, status| {
        dev.hive(
            repo,
            &[
                "dev",
                "import",
                "--source",
                path(&backup),
                "--target",
                path(target),
            ],
            status,
        )
    };
    let source_before = tree(&source);
    let bundle = backup.join("assets.bundle");
    let bytes = fs::read(&bundle).unwrap();
    fs::write(&bundle, "invalid").unwrap();
    let broken = tree(&backup);
    import(&copy, 7);
    assert_eq!(tree(&backup), broken);
    assert!(tree(&data).is_empty());
    assert!(!root.join("state/hive-dev").exists());
    fs::write(&bundle, bytes).unwrap();
    let snapshot = tree(&backup);
    import(&root.join("outside"), 2);
    let invalid = data.join("copy\r");
    assert_eq!(import(&invalid, 2)["error"]["code"], "INVALID_CONFIG");
    assert!(tree(&data).is_empty());
    assert!(!root.join("state/hive-dev").exists());
    assert_eq!(tree(&source), source_before);
    let list = |device: &Device, workspace: &Path| {
        device.hive(repo, &["area", "list", "--workspace", path(workspace)], 0)
    };
    let write = |device: &Device, workspace: &Path, slug| {
        Request::preview(
            device,
            workspace,
            &["area", "create", "--slug", slug, "--name", slug],
        )
        .confirm(device);
    };
    let stop_other = |device: &Device, workspace: &Path| {
        device.error(
            repo,
            &["workspace", "stop", "--workspace", path(workspace)],
            2,
            "INVALID_CONFIG",
        );
    };

    with_launch(&regular, &source, |port, launch| {
        let original = list(&regular, &source);
        let imported = import(&copy, 0);
        assert_eq!(imported["data"]["workspace_id"], id);
        assert_eq!(imported["data"]["active_root"], "matched");
        assert!(imported["data"].get("conversations_restored").is_none());
        assert!(!copy.join("conversations").exists());
        assert_eq!(
            imported["data"]["db_commit"],
            original["context"]["db_commit"]
        );
        import(&data.join("duplicate"), 5);
        assert!(!data.join("duplicate").exists());
        assert_eq!(tree(&backup), snapshot);
        assert_eq!(
            dev.hive(repo, &["workspace", "status"], 0)["data"]["workspace_root"],
            path(&copy)
        );
        with_running(&dev, &copy, |dev_port| {
            assert_ne!(dev_port, port);
            stop_other(&dev, &source);
            stop_other(&regular, &copy);
            assert_eq!(list(&dev, &copy)["data"], original["data"]);
            write(&dev, &copy, "development");
            assert_eq!(list(&regular, &source), original);
            let changed = list(&dev, &copy);
            assert_ne!(
                changed["context"]["db_commit"],
                original["context"]["db_commit"]
            );
            write(&regular, &source, "regular");
            assert_eq!(list(&dev, &copy), changed);
            assert_eq!(
                list(&regular, &source)["data"]["items"][1]["slug"],
                "regular"
            );
            check_work_root(&regular, &dev, &id, &source, &copy);
            // Even a complete target and valid inherited regular credentials
            // cannot bypass the development registration or select its peer.
            let read = |device: &Device, args: &[&str], endpoint, status| {
                let result = device
                    .command(&device.binary, repo)
                    .env("HIVE_DOLT_USER", launch["reader_user"].as_str().unwrap())
                    .env(
                        "HIVE_DOLT_PASSWORD",
                        fs::read_to_string(launch["reader_password_file"].as_str().unwrap())
                            .unwrap(),
                    )
                    .arg("--json")
                    .args(args)
                    .args([
                        "--workspace-id",
                        &id,
                        "--database",
                        "db",
                        "--port",
                        endpoint,
                    ])
                    .output()
                    .unwrap();
                response(result, status)
            };
            let areas = ["area", "list"];
            assert_eq!(
                read(&regular, &areas, port, 0)["data"]["items"][1]["slug"],
                "regular"
            );
            read(&dev, &areas, port, 7);
            read(&dev, &["task", "list", "--area", AREA], port, 7);
            read(
                &dev,
                &["task", "list", "--area", AREA, "--workspace", path(&copy)],
                port,
                7,
            );
            assert_eq!(read(&dev, &areas, dev_port, 0)["data"], changed["data"]);
            let regular_before = list(&regular, &source);
            let marker = root
                .join("state/hive/workspaces")
                .join(&id)
                .join("pending-request.json");
            assert!(!marker.exists());
            let select = |endpoint, status| {
                dev.hive(
                    repo,
                    &[
                        "--agent",
                        "--workspace",
                        path(&copy),
                        "task",
                        "select",
                        ISSUE,
                        "--area",
                        AREA,
                        "--if-match",
                        &format!("{ISSUE}={REV}"),
                        "--actor",
                        "trial-planner",
                        "--request-id",
                        ABSENT,
                        "--workspace-id",
                        &id,
                        "--database",
                        "db",
                        "--port",
                        endpoint,
                    ],
                    status,
                )
            };
            let refusal = select(port, 7);
            assert_eq!(refusal["error"]["code"], "AUTHORITY_UNVERIFIED");
            // Registered resolution adds the selected workspace and its source.
            assert!(
                refusal["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(&format!(
                        "The selected workspace is '{}' (source cli).",
                        path(&copy)
                    )),
                "{refusal}"
            );
            assert_eq!(list(&dev, &copy), changed);
            let selected = select(dev_port, 0);
            assert_eq!(selected["data"]["outcome"], "confirmed");
            assert_eq!(selected["data"]["result"]["status"], "todo");
            assert_eq!(list(&regular, &source), regular_before);
            assert!(!marker.exists());
            for args in [
                &["workspace", "status"][..],
                &["workspace", "doctor", "--workspace", path(&copy)],
                &["config", "show", "--scope", "resolved"],
            ] {
                read(&dev, args, port, 7);
                read(&dev, args, dev_port, 0);
            }
        });
        assert_eq!(
            list(&regular, &source)["data"]["items"][1]["slug"],
            "regular"
        );
    });
    with_running(&dev, &copy, |_| {
        with_running(&regular, &source, |_| {
            assert_eq!(
                list(&regular, &source)["data"]["items"][1]["slug"],
                "regular"
            );
        });
        assert_eq!(list(&dev, &copy)["data"]["items"][0]["slug"], "development");
    });
    assert_eq!(tree(&backup), snapshot);
}

fn check_work_root(regular: &Device, dev: &Device, id: &str, source: &Path, copy: &Path) {
    let repo = &regular.repo;
    let setup = [
        "config",
        "setup",
        "--workspace-slug",
        "trial",
        "--area",
        "fixture",
        "--project",
        "kit",
    ];
    let draft = [
        "draft",
        "new",
        "task",
        "--builtin",
        "hivetask-rpi-lite",
        "--title",
        "Fixture",
    ];
    let status = ["draft", "status", "--actor", "trial"];
    regular.bindings(source, id, "trial", "kit");
    regular.hive(repo, &setup, 0);
    let original = regular.hive(repo, &draft, 0);
    let legacy = repo.join(".local/hive/hive.yml");
    fs::write(&legacy, "invalid legacy file").unwrap();
    let before = tree(repo);
    let missing = dev.hive(repo, &setup, 2);
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hive-dev/scope-bindings.yml")
    );
    dev.bindings(copy, id, "trial", "kit");
    let attached = dev.hive(repo, &setup, 0);
    assert_eq!(attached["data"]["workspace_root"], path(copy));
    assert_eq!(dev.hive(repo, &status, 0)["data"]["items"], json!([]));
    let new = dev.hive(repo, &draft, 0);
    let file = Path::new(new["data"]["path"].as_str().unwrap());
    assert!(file.starts_with(dev.fixture.0.join("data/hive-dev/drafts")));
    assert!(file.is_file());
    assert_eq!(
        dev.hive(repo, &status, 0)["data"]["items"][0]["path"],
        new["data"]["path"]
    );
    assert_eq!(tree(repo), before);
    fs::remove_file(legacy).unwrap();
    let ordinary = regular.hive(repo, &status, 0);
    assert_eq!(ordinary["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        ordinary["data"]["items"][0]["path"],
        original["data"]["path"]
    );
}

fn development_workspace() -> (Device, PathBuf, String) {
    let mut dev = Device::new("external");
    dev.development = true;
    let workspace = dev.fixture.0.join("data/hive-dev/nondefault");
    fs::create_dir_all(&workspace).unwrap();
    let id = init(&dev, &workspace);
    (dev, workspace, id)
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn complete_development_reads_use_the_launch_without_an_attachment() {
    let (dev, workspace, id) = development_workspace();
    let config = dev.fixture.0.join("config/hive-dev");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.yml"),
        "version: 1\noutput: {format: json}\n",
    )
    .unwrap();
    with_running(&dev, &workspace, |port| {
        let run = |args: &[&str], database: &str| {
            dev.command(&dev.binary, &dev.repo)
                .args(args)
                .args([
                    "--workspace-id",
                    &id,
                    "--database",
                    database,
                    "--port",
                    port,
                ])
                .output()
                .unwrap()
        };
        for args in [
            &["area", "list"][..],
            &["project", "list"],
            &["validate", "--all"],
            &["resource", "list", "--all"],
            &["label", "list", "--all"],
            &["directive", "list", "--workspace-scope"],
        ] {
            let report = response(run(args, "db"), 0);
            assert_eq!(report["context"]["workspace_id"], id, "{args:?}");
        }
        let areas = ["area", "list"];
        assert_eq!(
            response(run(&areas, "other"), 7)["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        let text = run(&["area", "list", "--format", "text"], "db");
        assert!(text.status.success() && text.stdout.starts_with(b"area list\n"));
    });
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn explicit_issue_views_keep_the_requested_scope_with_or_without_an_attachment() {
    let (dev, workspace, id) = development_workspace();
    dev.sql(&workspace, &format!(
        "INSERT INTO areas (id, slug, name, revision) VALUES
           ('{AREA}', 'fixture', 'Fixture', '{REV}'), ('{OTHER_AREA}', 'other', 'Other', '{REV}');
         INSERT INTO projects (id, name, status, revision) VALUES ('{PROJECT}', 'Kit', 'active', '{REV}');
         INSERT INTO issues (id, number, area_id, title, type, status, hold_reason, revision, created_at, updated_at) VALUES
           ('{ISSUE}', 1, '{AREA}', 'Member', 'task', 'todo', NULL, '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
           ('{ABSENT}', 2, '{AREA}', 'Outside project', 'task', 'todo', 'On hold', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6)),
           ('{PARENT}', 3, '{OTHER_AREA}', 'Other area', 'task', 'todo', NULL, '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}'), ('{PROJECT}', '{PARENT}');
         UPDATE workspace_counters SET next_value = 4 WHERE name = 'issue_number';
         CALL DOLT_COMMIT('-am','Seed explicit scopes','--author','Synthetic <fixture@example.invalid>');"
    ));
    with_running(&dev, &workspace, |port| {
        let endpoint = ["--workspace-id", &id, "--database", "db", "--port", port];
        let query = |view, scope: &[&str], status| {
            dev.hive(
                &dev.repo,
                &[&["task", view][..], scope, &endpoint].concat(),
                status,
            )
        };
        let check_explicit = || {
            for args in [
                &["task", "show", ISSUE][..],
                &["artifact", "list", "--scope", &format!("area:{AREA}")],
            ] {
                let result = dev.hive(&dev.repo, &[args, &endpoint].concat(), 0);
                assert_eq!(result["context"]["workspace_id"], id);
            }
            for (view, count) in [("list", 2), ("ready", 1), ("blocked", 1)] {
                let reply = query(view, &["--workspace", path(&workspace), "--area", AREA], 0);
                assert_eq!(reply, query(view, &["--area", AREA], 0));
                assert_eq!(
                    reply["context"]["scope"],
                    json!({"kind":"area", "id": AREA})
                );
                assert_eq!(reply["data"]["items"].as_array().unwrap().len(), count);
            }
            for scope in [
                &["--project", PROJECT][..],
                &["--project-only", "--project", PROJECT],
            ] {
                let reply = query("list", scope, 0);
                assert_eq!(
                    reply["context"]["scope"],
                    json!({"kind":"project", "id":PROJECT})
                );
                assert_eq!(reply["data"]["items"].as_array().unwrap().len(), 2);
            }
            assert_eq!(
                query("list", &["--all"], 0)["data"]["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                3
            );
            assert_eq!(
                query("list", &["--area", AREA, "--project", PROJECT], 2)["error"]["code"],
                "AMBIGUOUS_SCOPE"
            );
        };
        check_explicit();
        let wrong = workspace.with_file_name("absent");
        assert_eq!(
            query("list", &["--workspace", path(&wrong), "--area", AREA], 3)["error"]["code"],
            "NOT_FOUND"
        );
        dev.bindings(&workspace, &id, "trial", "kit");
        dev.hive(
            &dev.repo,
            &[
                "config",
                "setup",
                "--workspace-slug",
                "trial",
                "--area",
                "fixture",
                "--project",
                "kit",
            ],
            0,
        );
        check_explicit();
        check_endpoint_output(&dev, &endpoint);
        for scope in [
            &[][..],
            &["--work-root", path(&dev.repo), "--area", AREA],
            &[
                "--workspace",
                path(&workspace),
                "--area",
                AREA,
                "--project",
                PROJECT,
            ],
        ] {
            let reply = query("list", scope, 0);
            assert_eq!(reply["context"]["scope"]["kind"], "area_project");
            assert_eq!(reply["data"]["items"].as_array().unwrap().len(), 1);
        }
        dev.error(
            &dev.repo,
            &[
                "task",
                "list",
                "--area",
                AREA,
                "--workspace-id",
                &id,
                "--database",
                "other",
                "--port",
                port,
            ],
            7,
            "AUTHORITY_UNVERIFIED",
        );
    });
}

fn check_endpoint_output(dev: &Device, endpoint: &[&str]) {
    let config = dev.fixture.0.join("config/hive-dev");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.yml"),
        "version: 1\noutput: {format: json}\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        dev.command(&dev.binary, &dev.repo)
            .args(args)
            .args(endpoint)
            .output()
            .unwrap()
    };
    for view in ["list", "ready", "blocked"] {
        let report = response(run(&["task", view, "--all"]), 0);
        assert_eq!(report["command"], format!("task {view}"));
        assert_eq!(report["context"]["scope"]["kind"], "all");
    }
    assert_eq!(
        response(run(&["task", "list", "--all", "--area", AREA]), 2)["error"]["code"],
        "AMBIGUOUS_SCOPE"
    );
    assert_eq!(
        response(run(&["--agent", "area", "list"]), 0),
        response(run(&["area", "list"]), 0)
    );
    let text = run(&["task", "list", "--all", "--format", "text"]);
    assert!(text.status.success() && text.stdout.starts_with(b"task list\n"));
    fs::write(
        config.join("config.yml"),
        "version: 1\noutput: {format: text}\n",
    )
    .unwrap();
    assert_eq!(run(&["task", "list", "--all"]).stdout, text.stdout);
    for flag in ["--json", "--format=json"] {
        assert_eq!(
            response(run(&[flag, "task", "list", "--all"]), 0)["command"],
            "task list"
        );
    }
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn pending_diagnostics_verify_the_development_endpoint_without_resolving_the_write() {
    let (dev, workspace, id) = development_workspace();
    with_running(&dev, &workspace, |port| {
        let inspect = |action, database, status| {
            dev.hive(
                &dev.repo,
                &[
                    "workspace",
                    action,
                    "--workspace",
                    path(&workspace),
                    "--workspace-id",
                    &id,
                    "--database",
                    database,
                    "--port",
                    port,
                ],
                status,
            )
        };
        let before = inspect("doctor", "db", 0);
        assert_eq!(before["data"]["committed_identity"]["workspace_id"], id);
        assert_eq!(
            before["data"]["working_set"],
            json!({"staged":"clean", "working":"clean"})
        );
        let state = dev.fixture.0.join("state/hive-dev/workspaces").join(&id);
        let marker = state.join("pending-request.json");
        let unresolved = br#"{"request_id":"incomplete-synthetic-intent"}"#;
        fs::write(&marker, unresolved).unwrap();
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
        for action in ["doctor", "status"] {
            let reply = inspect(action, "db", 0);
            assert_eq!(reply["data"]["state"], "recovery_required");
            assert_eq!(reply["data"]["pending_request"], "recorded");
            assert_eq!(
                reply["data"]["committed_identity"],
                before["data"]["committed_identity"]
            );
            if action == "doctor" {
                assert_eq!(reply["data"]["working_set"], before["data"]["working_set"]);
            }
            assert_eq!(
                inspect(action, "other", 7)["error"]["code"],
                "AUTHORITY_UNVERIFIED"
            );
        }
        dev.error(
            &dev.repo,
            &[
                "area",
                "create",
                "--direct",
                "--slug",
                "blocked",
                "--name",
                "Blocked",
                "--actor",
                "operator",
                "--request-id",
                REQUEST,
                "--workspace",
                path(&workspace),
            ],
            8,
            "COMMIT_UNCERTAIN",
        );
        assert_eq!(fs::read(&marker).unwrap(), unresolved);
        assert_eq!(
            inspect("status", "db", 0)["data"]["committed_identity"],
            before["data"]["committed_identity"]
        );
    });
}
