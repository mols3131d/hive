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
        assert_eq!(probe.stdout, b"hive-dev/1\n");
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
    let inside = fixture.0.join(".local/share/hive-dev/v2/test");
    fs::create_dir_all(&inside).unwrap();
    let before = tree(&fixture.0);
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
            ".local/share/hive-dev/v2/../../../../ordinary",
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
#[ignore = "requires pinned Dolt and native Git"]
fn development_init_and_config_select_only_development_roots() {
    let mut dev = Device::new("external");
    dev.development = true;
    let root = &dev.fixture.0;
    let data = root.join("data/hive-dev/v2/work");
    fs::create_dir_all(&data).unwrap();
    let id = init(&dev, &data);
    assert!(
        root.join("state/hive-dev/v2/workspaces")
            .join(id)
            .join("active-root.json")
            .is_file()
    );
    assert!(!root.join("state/hive").exists());
    let config = root.join("config/hive-dev");
    let regular = root.join("config/hive");
    fs::create_dir_all(config.join("v2")).unwrap();
    fs::create_dir(&regular).unwrap();
    fs::write(regular.join("config.yml"), "invalid").unwrap();
    let status = ["workspace", "status"];
    fs::write(
        config.join("v2/config.yml"),
        json!({"version":2,"workspace":data}).to_string(),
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
    let data = root.join("data/hive-dev/v2");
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
        assert_eq!(imported["data"]["conversations_restored"], false);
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
            assert_eq!(read(&dev, &areas, dev_port, 0)["data"], changed["data"]);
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
    let draft = ["draft", "new", "issue", "--title", "Fixture"];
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
