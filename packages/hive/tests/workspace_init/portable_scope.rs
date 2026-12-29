use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};

const WORKSPACE_SCOPE_SQL: &str = include_str!("../../../../tests/fixtures/workspace-scope.sql");
const AREA: &str = "01900000-0000-7000-8000-000000000002";
const OTHER_AREA: &str = "01900000-0000-7000-8000-000000000003";
const PARENT: &str = "01900000-0000-7000-8000-000000000004";
const PROJECT: &str = "01900000-0000-7000-8000-000000000005";
const ISSUE: &str = "01900000-0000-7000-8000-000000000006";
const REV: &str = "01900000-0000-7000-8000-000000000007";
const REQUEST: &str = "01900000-0000-4000-8000-000000000008";
const ABSENT: &str = "01900000-0000-7000-8000-000000000009";

#[derive(Clone)]
struct Device {
    fixture: std::sync::Arc<Fixture>,
    development: bool,
    binary: PathBuf,
    dolt: PathBuf,
    git: PathBuf,
    repo: PathBuf,
}

impl Device {
    fn new(repo_name: &str) -> Self {
        let fixture = Fixture::new();
        for dir in ["home", "config", "state", "data", "runtime", "bin"] {
            DirBuilder::new()
                .mode(0o700)
                .create(fixture.0.join(dir))
                .unwrap();
        }
        let dolt = PathBuf::from(std::env::var_os("HIVE_DOLT_BIN").unwrap());
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        symlink(&dolt, fixture.0.join("bin/dolt")).unwrap();
        symlink(&git, fixture.0.join("bin/git")).unwrap();
        let repo = fixture.dir(repo_name);
        let binary = std::env::var_os("HIVE_RUNTIME_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into())
            .into();
        let device = Self {
            fixture: std::sync::Arc::new(fixture),
            development: false,
            binary,
            dolt,
            git,
            repo,
        };
        checked(device.command(&device.git, &device.repo).args([
            "init",
            "-q",
            "--initial-branch=main",
        ]));
        checked(device.command(&device.git, &device.repo).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "Synthetic project",
            "--allow-empty",
        ]));
        device
    }

    fn command(&self, program: &Path, cwd: &Path) -> Command {
        let root = &self.fixture.0;
        let mut command = Command::new(program);
        command
            .env_clear()
            .current_dir(cwd)
            .env("HOME", root.join("home"))
            .env("PATH", root.join("bin"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("DOLT_ROOT_PATH", root.join("home"))
            .env("DOLT_DISABLE_VERSION_CHECKS", "true")
            .env("DOLT_DISABLE_EVENT_FLUSH", "true")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        if self.development && program == self.binary {
            command.env("HIVE_DEV", "1");
        }
        command
    }

    fn hive(&self, cwd: &Path, args: &[&str], status: i32) -> Value {
        let out = self
            .command(&self.binary, cwd)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        let reply = response(out, status);
        assert_eq!(reply["ok"], status == 0);
        reply
    }

    fn error(&self, cwd: &Path, args: &[&str], status: i32, code: &str) -> Value {
        let reply = self.hive(cwd, args, status);
        assert_eq!(reply["error"]["code"], code, "{reply}");
        println!("{reply}");
        reply
    }

    fn sql(&self, workspace: &Path, query: &str) -> Value {
        let bytes = checked(
            self.command(&self.dolt, &workspace.join("db"))
                .args(["sql", "-r", "json", "-q", query]),
        );
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    fn bindings(&self, workspace: &Path, id: &str, alias: &str, project_alias: &str) -> PathBuf {
        let file = self.fixture.0.join(if self.development {
            "config/hive-dev/scope-bindings.yml"
        } else {
            "config/hive/scope-bindings.yml"
        });
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            json!({
                "version": 1, "workspaces": [{
                    "alias": alias, "workspace_id": id, "root": workspace,
                    "projects": {project_alias: PROJECT}
                }]
            })
            .to_string(),
        )
        .unwrap();
        file
    }

    fn worktree(&self, name: &str) -> PathBuf {
        let root = self.fixture.0.join(name);
        checked(self.command(&self.git, &self.repo).args([
            "worktree",
            "add",
            "-q",
            "--detach",
            path(&root),
            "HEAD",
        ]));
        root
    }
}

fn path(value: &Path) -> &str {
    value.to_str().unwrap()
}

// Match the v1 YAML previously stored in a worktree, including quoted paths.
fn seed_legacy_selection(root: &Path, workspace: &Path, id: &str, area: &str) -> PathBuf {
    let file = root.join(".local/hive/hive.yml");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(file.parent().unwrap())
        .unwrap();
    let bytes = format!(
        "version: 1\nwork_root: {}\nworkspace: {}\nworkspace_id: {id}\narea_id: {area}\nproject_id: {PROJECT}\n",
        json!(root),
        json!(workspace),
    );
    fs::write(&file, bytes).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    file
}

fn verified_work_root_report(
    device: &Device,
    root: &Path,
    workspace_id: &str,
    port: &str,
) -> Value {
    let show = ["config", "show", "--scope", "work-root"];
    let mut registered = device.hive(root, &[&show[..], &["--verify-runtime"]].concat(), 0);
    let explicit = device.hive(
        root,
        &[
            &show[..],
            &[
                "--workspace-id",
                workspace_id,
                "--database",
                "db",
                "--port",
                port,
            ],
        ]
        .concat(),
        0,
    );
    let data = registered["data"].as_object_mut().unwrap();
    assert_eq!(
        data.remove("runtime_target"),
        Some(
            json!({"workspace_id": workspace_id, "database": "db", "port": port.parse::<u16>().unwrap()})
        )
    );
    assert_eq!(
        data["sources"]
            .as_object_mut()
            .unwrap()
            .remove("runtime_target"),
        Some(json!("owned-runtime"))
    );
    assert_eq!(registered, explicit);
    explicit
}

fn checked(command: &mut Command) -> Vec<u8> {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    output.stdout
}

fn tree(root: &Path) -> std::collections::BTreeMap<PathBuf, String> {
    fn walk(root: &Path, path: &Path, entries: &mut std::collections::BTreeMap<PathBuf, String>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let key = path.strip_prefix(root).unwrap().to_owned();
            if entry.file_type().unwrap().is_dir() {
                entries.insert(key, "directory".into());
                walk(root, &path, entries);
            } else {
                entries.insert(
                    key,
                    format!("{:x}", Sha256::digest(fs::read(path).unwrap())),
                );
            }
        }
    }
    let mut entries = std::collections::BTreeMap::new();
    walk(root, root, &mut entries);
    entries
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn portable_scope_concurrent_setup_and_override() {
    let device = Device::new("kit");
    let pair = |name, init: fn(&Device, &Path) -> String| {
        let workspace = device.fixture.dir(name);
        let id = init(&device, &workspace);
        let seed = WORKSPACE_SCOPE_SQL
            .replace("{area}", AREA)
            .replace("{project}", PROJECT)
            .replace("{revision}", REV);
        device.sql(&workspace, &seed);
        (workspace, id)
    };
    let (first, first_id) = pair("first-data", project_slug::init);
    let (second, second_id) = pair("second-data", project_slug::init_v1);
    let (first_listener, second_listener) = (
        std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(),
    );
    let first_port = first_listener.local_addr().unwrap().port().to_string();
    let second_port = second_listener.local_addr().unwrap().port().to_string();
    drop((first_listener, second_listener));
    let start = |root: &Path, port: &str| {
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
    };
    let stop = |root: &Path| {
        device.hive(
            &device.repo,
            &["workspace", "stop", "--workspace", path(root)],
            0,
        );
    };
    start(&first, &first_port);
    let second_start = std::panic::catch_unwind(|| start(&second, &second_port));
    if let Err(panic) = second_start {
        stop(&first);
        std::panic::resume_unwind(panic);
    }
    let result = std::panic::catch_unwind(|| {
        let config = device.fixture.0.join("config");
        fs::create_dir_all(config.join("hive")).unwrap();
        fs::write(
            config.join("hive/scope-bindings.yml"),
            json!({"version": 1, "workspaces": [
                {"alias": "first", "workspace_id": first_id, "root": first},
                {"alias": "second", "workspace_id": second_id, "root": second, "projects": {"kit": PROJECT}},
            ]}).to_string(),
        )
        .unwrap();
        let portable = device.fixture.0.join("first-scope.yml");
        fs::write(
            &portable,
            json!({"version": 1, "workspace_id": first_id, "area_id": AREA, "project_id": PROJECT})
                .to_string(),
        )
        .unwrap();
        let root = device.worktree("race");
        let other = device.worktree("unrelated");
        let apply = [
            "config",
            "setup",
            "--from-file",
            path(&portable),
            "--workspace-id",
            &first_id,
            "--database",
            "db",
            "--port",
            &first_port,
        ];
        let attachment = [
            "config",
            "setup",
            "--workspace-slug",
            "second",
            "--area",
            "fixture",
            "--project",
            "kit",
        ];
        let root_before = tree(&root);
        let gate = fs::File::open(&root).unwrap();
        // SAFETY: The file descriptor is held until both setup calls reach publication.
        assert_eq!(unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_EX) }, 0);
        let attached_v1 = device.hive(&other, &attachment, 0);
        let before = tree(&config);
        let spawn = |args: &[&str]| {
            device
                .command(&device.binary, &root)
                .arg("--json")
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut left = spawn(&apply);
        let mut right = spawn(&attachment);
        let lifecycle_busy = |id: &str| {
            let file = fs::File::open(
                device
                    .fixture
                    .0
                    .join("state/hive/workspaces")
                    .join(id)
                    .join("lock"),
            )
            .unwrap();
            // SAFETY: The file descriptor is live and any successful probe unlocks on drop.
            (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }) != 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let both_waited = loop {
            if left.try_wait().unwrap().is_some() || right.try_wait().unwrap().is_some() {
                break false;
            }
            if lifecycle_busy(&first_id) && lifecycle_busy(&second_id) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(20));
        };
        // Keep the gate held across a sustained interval after observing both
        // lifecycle locks. Acquiring those locks alone can briefly be true
        // while an implementation with no work-root lock is about to publish.
        let held_until = Instant::now() + Duration::from_millis(500);
        let unpublished = loop {
            if left.try_wait().unwrap().is_some()
                || right.try_wait().unwrap().is_some()
                || tree(&root) != root_before
                || tree(&config) != before
            {
                break false;
            }
            if Instant::now() >= held_until {
                break true;
            }
            thread::sleep(Duration::from_millis(20));
        };
        drop(gate);
        let left = left.wait_with_output().unwrap();
        let right = right.wait_with_output().unwrap();
        assert!(
            both_waited && unpublished,
            "Both selectors must wait behind the canonical root lock."
        );
        assert_eq!(tree(&root), root_before);
        assert_eq!(
            fs::read_dir(config.join("hive/work-roots"))
                .unwrap()
                .count(),
            2
        );
        let (winner, loser, id) = if left.status.success() {
            (left, right, &first_id)
        } else {
            (right, left, &second_id)
        };
        let win = response(winner, 0);
        let loss = response(loser, 5);
        assert_eq!(loss["error"]["code"], "ALREADY_EXISTS");
        let show = ["config", "show", "--scope", "work-root", "--verify-runtime"];
        let won = device.hive(&root, &show, 0);
        assert_eq!(won["data"]["workspace_id"], *id);
        assert_eq!(won["data"]["sources"]["work_root_config"], "xdg-attachment");
        assert_eq!(
            won["data"]["work_root_config"],
            win["data"]["work_root_config"]
        );
        println!("race winner={win}\nrace refusal={loss}");

        let normal = device.hive(&other, &show, 0);
        let legacy_report = verified_work_root_report(&device, &other, &second_id, &second_port);
        assert_eq!(
            legacy_report["data"]["dolt_commit"],
            attached_v1["data"]["dolt_commit"]
        );
        assert_eq!(legacy_report["data"]["project_alias"], "kit");
        for report in [&attached_v1, &legacy_report] {
            for key in ["project_name", "project_slug"] {
                assert!(report["data"].get(key).is_none(), "{report}");
                assert!(report["data"]["sources"].get(key).is_none(), "{report}");
            }
        }
        let stored = normal["data"]["work_root_config"].as_str().unwrap();
        let stored_bytes = fs::read(stored).unwrap();
        assert_eq!(
            normal["data"]["sources"]["work_root_config"],
            "xdg-attachment"
        );
        assert_eq!(normal["data"]["sources"]["workspace_root"], "scope-binding");
        assert_eq!(
            normal["data"]["verification"]["scope_binding"],
            "descriptor-matched"
        );
        let overrides = [
            &show[..],
            &[
                "--workspace",
                path(&first),
                "--area",
                AREA,
                "--project",
                PROJECT,
            ],
        ]
        .concat();
        let overridden = device.hive(&other, &overrides, 0);
        let data = &overridden["data"];
        assert_eq!(data["work_root_config"], stored);
        assert_eq!(data["workspace_root"], path(&first));
        assert_eq!(data["workspace_id"], first_id);
        assert_eq!(data["runtime_target"]["workspace_id"], first_id);
        assert_eq!(data["verification"]["scope_membership"], "verified");
        assert!(data["verification"].get("scope_binding").is_none());
        for field in ["workspace", "workspace_root", "area", "project"] {
            assert_eq!(data["sources"][field], "cli");
        }
        assert_eq!(data["sources"]["work_root_config"], "xdg-attachment");
        assert_eq!(fs::read(stored).unwrap(), stored_bytes);
        assert!(!other.join(".local").exists());
        println!("ordinary attachment={normal}\noverridden attachment={overridden}");

        // An existing v1 worktree file takes precedence over a different XDG selection.
        let local = seed_legacy_selection(&other, &first, &first_id, AREA);
        let local_before = fs::read(&local).unwrap();
        let preferred = verified_work_root_report(&device, &other, &first_id, &first_port);
        assert_eq!(preferred["data"]["workspace_id"], first_id);
        assert_eq!(preferred["data"]["work_root_config"], path(&local));
        assert_eq!(
            preferred["data"]["sources"]["work_root_config"],
            "legacy-work-root"
        );
        for args in [&apply[..], &attachment[..]] {
            device.error(&other, args, 5, "ALREADY_EXISTS");
        }
        assert_eq!(fs::read(local).unwrap(), local_before);
        assert_eq!(fs::read(stored).unwrap(), stored_bytes);
    });
    stop(&second);
    stop(&first);
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn portable_scope_installed_worktree_and_inactive_restore() {
    let a = Device::new("kit-a");
    let b = Device::new("kit-b");
    let source = a.fixture.dir("data-a");
    let restored = b.fixture.0.join("data-b");
    let init = a.hive(
        &a.repo,
        &[
            "workspace",
            "init",
            "--register-runtime",
            "--target",
            path(&source),
        ],
        0,
    );
    let id = init["data"]["workspace_id"].as_str().unwrap();
    let bindings = a.bindings(&source, id, "fixture-a", "kit-alpha");
    let ordinary = a.worktree("readable-a");
    let legacy = a.worktree("legacy-a");
    let applied = a.worktree("applied-a");
    let invalid = a.worktree("invalid-a");
    let child = ordinary.join("nested");
    fs::create_dir(&child).unwrap();

    a.sql(&source, &format!(
        "INSERT INTO areas (id, slug, name, revision) VALUES
          ('{PARENT}', 'team', 'Team', '{REV}'),
          ('{OTHER_AREA}', 'dogfooding', 'Other root', '{REV}');
         INSERT INTO areas (id, parent_id, slug, name, revision)
          VALUES ('{AREA}', '{PARENT}', 'dogfooding', 'Selected child', '{REV}');
         INSERT INTO projects (id, name, status, revision)
          VALUES ('{PROJECT}', 'Synthetic kit', 'active', '{REV}');
         INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at)
          VALUES ('{ISSUE}', 1, '{AREA}', 'Synthetic issue', 'task', 'todo', 'Synthetic criteria', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}');
         UPDATE workspace_counters SET next_value = 2 WHERE name = 'issue_number';
         CALL DOLT_COMMIT('-am', 'Seed portable scope', '--author', 'Synthetic <fixture@example.invalid>');"
    ));
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let start = |workspace: &Path| {
        [
            "workspace",
            "start",
            "--dolt-bin",
            path(&a.dolt),
            "--port",
            &port,
        ]
        .into_iter()
        .map(str::to_owned)
        .chain(["--workspace".into(), path(workspace).to_owned()])
        .collect::<Vec<_>>()
    };
    let start_source = start(&source);
    a.hive(
        &a.repo,
        &start_source.iter().map(String::as_str).collect::<Vec<_>>(),
        0,
    );
    let result = std::panic::catch_unwind(|| {
        let setup = [
            "config",
            "setup",
            "--workspace-slug",
            "fixture-a",
            "--area",
            "team/dogfooding",
            "--project",
            "kit-alpha",
        ];
        let show = ["config", "show", "--scope", "work-root", "--verify-runtime"];
        let repo_before = tree(&a.repo);
        let ordinary_before = tree(&ordinary);
        let selection = a.hive(&ordinary, &setup, 0);
        assert_eq!(selection["data"]["area_id"], AREA);
        assert_eq!(selection["data"]["project_id"], PROJECT);
        assert_eq!(selection["data"]["area_path"], "team/dogfooding");
        let verified = a.hive(&child, &show, 0);
        assert_eq!(verified["data"]["workspace_alias"], "fixture-a");
        assert_eq!(verified["data"]["project_alias"], "kit-alpha");
        assert_eq!(verified["data"]["runtime_target"]["workspace_id"], id);
        println!("{verified}");
        let ready = a.hive(&child, &["task", "ready"], 0);
        assert!(ready["data"].to_string().contains(ISSUE), "{ready}");
        a.hive(&child, &["artifact", "list"], 0);
        let partial = a.hive(&child, &[&show[..], &["--area", OTHER_AREA]].concat(), 0);
        assert_eq!(partial["data"]["area_id"], OTHER_AREA);
        assert_eq!(partial["data"]["project_id"], PROJECT);
        assert_eq!(partial["data"]["sources"]["area"], "cli");
        assert_eq!(partial["data"]["sources"]["project"], "work-root");
        a.error(&invalid, &show, 2, "INVALID_CONFIG");

        let other_root = a.fixture.dir("other-data");
        a.hive(
            &a.repo,
            &["workspace", "init", "--target", path(&other_root)],
            0,
        );
        a.error(
            &child,
            &[&show[..], &["--workspace", path(&other_root)]].concat(),
            2,
            "INVALID_ARGUMENT",
        );
        let config = a.fixture.0.join("config");
        let before = tree(&config);
        let legacy_settings = seed_legacy_selection(&legacy, &source, id, AREA);
        let legacy_before = fs::read(&legacy_settings).unwrap();
        let legacy_show = verified_work_root_report(&a, &legacy, id, &port);
        assert_eq!(legacy_show["data"]["area_id"], AREA);
        assert_eq!(
            legacy_show["data"]["sources"]["work_root_config"],
            "legacy-work-root"
        );
        a.error(&legacy, &setup, 5, "ALREADY_EXISTS");
        assert_eq!(fs::read(&legacy_settings).unwrap(), legacy_before);
        assert_eq!(tree(&config), before);
        for (args, status, code) in [
            (["unknown", "team/dogfooding", "kit-alpha"], 3, "NOT_FOUND"),
            (
                ["fixture-a", "wrong/dogfooding", "kit-alpha"],
                3,
                "NOT_FOUND",
            ),
            (
                ["fixture-a", "team//dogfooding", "kit-alpha"],
                2,
                "INVALID_ARGUMENT",
            ),
            (["fixture-a", "team/dogfooding", "unknown"], 3, "NOT_FOUND"),
        ] {
            a.error(
                &invalid,
                &[
                    "config",
                    "setup",
                    "--workspace-slug",
                    args[0],
                    "--area",
                    args[1],
                    "--project",
                    args[2],
                ],
                status,
                code,
            );
        }
        let original = fs::read(&bindings).unwrap();
        let mut duplicate: Value = serde_json::from_slice(&original).unwrap();
        let entry = duplicate["workspaces"][0].clone();
        duplicate["workspaces"].as_array_mut().unwrap().push(entry);
        fs::write(&bindings, duplicate.to_string()).unwrap();
        a.error(&invalid, &setup, 2, "INVALID_CONFIG");
        fs::write(&bindings, &original).unwrap();
        assert_eq!(tree(&config), before);

        let portable = a.fixture.0.join("scope.yml");
        let legacy_export = a.fixture.0.join("legacy-scope.yml");
        for (worktree, output) in [(&ordinary, &portable), (&legacy, &legacy_export)] {
            let export = ["config", "export", "--destination", path(output)];
            a.hive(worktree, &export, 0);
            a.error(worktree, &export, 5, "ALREADY_EXISTS");
        }
        let bytes = fs::read(&portable).unwrap();
        assert_eq!(bytes, fs::read(legacy_export).unwrap());
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"version": 1, "workspace_id": id, "area_id": AREA, "project_id": PROJECT})
        );
        a.error(
            &legacy,
            &["config", "setup", "--from-file", path(&portable)],
            5,
            "ALREADY_EXISTS",
        );
        assert_eq!(fs::read(&legacy_settings).unwrap(), legacy_before);
        assert_eq!(tree(&config), before);
        let missing = a.fixture.0.join("missing-scope.yml");
        fs::write(
            &missing,
            json!({"version": 1, "workspace_id": id, "area_id": AREA, "project_id": ABSENT})
                .to_string(),
        )
        .unwrap();
        a.error(
            &invalid,
            &["config", "setup", "--from-file", path(&missing)],
            3,
            "NOT_FOUND",
        );
        a.error(
            &invalid,
            &[&setup[..], &["--database", "invalid"]].concat(),
            7,
            "AUTHORITY_UNVERIFIED",
        );
        assert_eq!(tree(&config), before);
        let applied_before = tree(&applied);
        a.bindings(&source, id, "renamed-workspace", "renamed-project");
        let reply = a.hive(
            &applied,
            &["config", "setup", "--from-file", path(&portable)],
            0,
        );
        assert_eq!(reply["data"]["sources"]["area"], "portable");
        assert_eq!(reply["data"]["workspace_alias"], "renamed-workspace");
        assert_eq!(reply["data"]["project_alias"], "renamed-project");
        assert_eq!(a.hive(&applied, &show, 0)["data"]["project_id"], PROJECT);
        assert_eq!(tree(&applied), applied_before);
        assert_eq!(tree(&ordinary), ordinary_before);
        assert_eq!(tree(&a.repo), repo_before);
        assert!(!invalid.join(".local").exists());

        let decision = a.fixture.0.join("artifact-decision.json");
        let body = a.fixture.0.join("artifact.md");
        let text = "# Synthetic portability fixture\n";
        fs::write(&body, text).unwrap();
        let actor = "fixture-author";
        let title = "Synthetic portable artifact";
        let fingerprint = json!([
            1,
            "artifact.create",
            id,
            AREA,
            actor,
            REV,
            "report",
            title,
            format!("{:x}", Sha256::digest(text))
        ]);
        fs::write(&decision, json!({"decision": "allow", "evidence": {
            "version": 1, "operation": "artifact.create", "workspace_id": id,
            "request_id": REQUEST, "area_id": AREA, "expected_area_revision": REV,
            "actor_ref": actor, "fingerprint": format!("{:x}", Sha256::digest(fingerprint.to_string())),
            "authorization_ref": "fixture-auth", "evidence_id": "fixture-evidence", "revision": "r1",
            "source_ref": "fixture-source", "issuer_ref": "fixture-issuer",
            "valid_from": "2000-01-01T00:00:00Z", "expires_at": "2099-01-01T00:00:00Z", "withdrawn": false,
        }}).to_string()).unwrap();
        let expected = format!("{AREA}={REV}");
        let create = [
            "artifact",
            "create",
            "--kind",
            "report",
            "--title",
            title,
            "--file",
            path(&body),
            "--actor",
            actor,
            "--request-id",
            REQUEST,
            "--if-match",
            &expected,
            "--evidence-file",
            path(&decision),
        ];
        let written = a.hive(&child, &create, 0);
        let replay = a.hive(&applied, &create, 0);
        assert_eq!(written["data"]["result"], replay["data"]["result"]);
        assert_eq!(
            written["data"]["confirmed_commit"],
            replay["data"]["confirmed_commit"]
        );
        assert_eq!(replay["data"]["outcome"], "replayed");
        let artifact = written["data"]["result"]["artifact_id"].as_str().unwrap();
        assert!(!artifact.is_empty());
        println!("{written}\n{replay}");
        a.hive(&child, &["task", "show", ISSUE], 0);
        a.hive(
            &child,
            &[
                "artifact",
                "show",
                artifact,
                "--scope",
                &format!("area:{AREA}"),
            ],
            0,
        );
        (
            portable,
            artifact.to_owned(),
            create.iter().map(ToString::to_string).collect::<Vec<_>>(),
        )
    });
    let stopped = a.hive(
        &a.repo,
        &["workspace", "stop", "--workspace", path(&source)],
        0,
    );
    assert_eq!(stopped["data"]["process_exit"], "pidfd_verified");
    let (portable, artifact, create) =
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));

    let snapshot = a.fixture.0.join("backup");
    let backup = a.hive(
        &a.repo,
        &[
            "backup",
            "create",
            "--workspace",
            path(&source),
            "--destination",
            path(&snapshot),
        ],
        0,
    );
    let manifest = &backup["data"]["manifest"];
    let restore = b.hive(
        &b.repo,
        &[
            "backup",
            "restore",
            "--source",
            path(&snapshot),
            "--target",
            path(&restored),
        ],
        0,
    );
    assert_eq!(restore["data"]["active_root"], "inactive");
    assert_eq!(restore["data"]["workspace_id"], id);
    assert_eq!(restore["data"]["db_commit"], manifest["dolt_commit"]);
    assert_eq!(
        restore["data"]["asset_commit"],
        manifest["asset_git_commit"]
    );
    let commit = manifest["dolt_commit"].as_str().unwrap();
    let query = format!(
        "SELECT w.workspace_id, a.id AS area_id, a.slug, p.id AS project_id,
                i.id AS issue_id, i.number, i.revision AS issue_revision,
                f.id AS artifact_id, f.revision AS artifact_revision, f.title,
                r.request_id, r.fingerprint
           FROM workspace_meta AS OF '{commit}' AS w
           JOIN areas AS OF '{commit}' AS a ON a.id = '{AREA}'
           JOIN projects AS OF '{commit}' AS p ON p.id = '{PROJECT}'
           JOIN project_issues AS OF '{commit}' AS membership ON membership.project_id = p.id
           JOIN issues AS OF '{commit}' AS i ON i.id = membership.issue_id AND i.area_id = a.id
           JOIN artifacts AS OF '{commit}' AS f ON f.id = '{artifact}'
           JOIN operation_receipts AS OF '{commit}' AS r ON r.request_id = '{REQUEST}'"
    );
    let read_only = |device: &Device, workspace: &Path, query: &str| {
        let output = checked(device.command(&device.dolt, &workspace.join("db")).args([
            &format!("--use-db=db/{commit}"),
            "sql",
            "-r",
            "json",
            "-q",
            query,
        ]));
        serde_json::from_slice::<Value>(&output).unwrap()
    };
    let expected = read_only(&a, &source, &query);
    assert_eq!(expected["rows"][0]["issue_id"], ISSUE);
    assert_eq!(expected["rows"][0]["artifact_id"], artifact);
    assert_eq!(expected["rows"][0]["workspace_id"], id);
    let read_only_guard = b
        .command(&b.dolt, &restored.join("db"))
        .args([
            &format!("--use-db=db/{commit}"),
            "sql",
            "-q",
            "UPDATE workspace_counters SET next_value = 1000 WHERE name = 'issue_number'",
        ])
        .output()
        .unwrap();
    assert!(!read_only_guard.status.success(), "{read_only_guard:?}");
    assert!(
        String::from_utf8_lossy(&read_only_guard.stderr)
            .to_lowercase()
            .contains("read-only"),
        "{read_only_guard:?}"
    );
    let state_query = "SELECT DOLT_HASHOF('HEAD') AS head, DOLT_HASHOF_DB('WORKING') AS working, DOLT_HASHOF_DB('STAGED') AS staged";
    let restored_before = b.sql(&restored, state_query);
    assert_eq!(a.sql(&source, state_query), restored_before);
    assert_eq!(read_only(&b, &restored, &query), expected);
    let history = |device: &Device, workspace: &Path| {
        checked(
            device
                .command(&device.dolt, &workspace.join("db"))
                .args(["log", "--oneline"]),
        )
    };
    assert_eq!(history(&a, &source), history(&b, &restored));
    let asset = checked(
        b.command(&b.git, &restored.join("assets"))
            .args(["rev-parse", "HEAD"]),
    );
    assert_eq!(
        String::from_utf8_lossy(&asset).trim(),
        manifest["asset_git_commit"]
    );
    println!(
        "restore={restore}\ncommitted={expected}\nhistory={}",
        String::from_utf8_lossy(&history(&b, &restored))
    );

    let incoming = b.fixture.0.join("scope.yml");
    fs::copy(portable, &incoming).unwrap();
    let binding = b.bindings(&restored, id, "fixture-b", "kit-beta");
    let b_root = b.worktree("apply-b");
    let apply = ["config", "setup", "--from-file", path(&incoming)];
    let config_before = tree(&b.fixture.0.join("config"));
    let state_before = tree(&b.fixture.0.join("state"));
    let error = b.error(&b_root, &apply, 7, "AUTHORITY_UNVERIFIED");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No active-root registration")
    );
    let missing_identity = b.fixture.0.join("wrong-scope.yml");
    fs::write(
        &missing_identity,
        json!({"version": 1, "workspace_id": ABSENT, "area_id": AREA, "project_id": PROJECT})
            .to_string(),
    )
    .unwrap();
    b.error(
        &b_root,
        &["config", "setup", "--from-file", path(&missing_identity)],
        3,
        "NOT_FOUND",
    );
    let correct = fs::read(&binding).unwrap();
    let wrong = b.fixture.dir("wrong-data");
    b.hive(&b.repo, &["workspace", "init", "--target", path(&wrong)], 0);
    b.bindings(&wrong, id, "fixture-b", "kit-beta");
    let error = b.error(&b_root, &apply, 7, "AUTHORITY_UNVERIFIED");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("descriptor UUID")
    );
    fs::write(binding, correct).unwrap();
    let start_b = start(&restored);
    b.error(
        &b_root,
        &start_b.iter().map(String::as_str).collect::<Vec<_>>(),
        7,
        "AUTHORITY_UNVERIFIED",
    );
    let mut write = create.iter().map(String::as_str).collect::<Vec<_>>();
    write.extend([
        "--workspace",
        path(&restored),
        "--workspace-id",
        id,
        "--database",
        "db",
        "--port",
        &port,
        "--area",
        AREA,
    ]);
    b.error(&b_root, &write, 7, "AUTHORITY_UNVERIFIED");
    assert_eq!(tree(&b.fixture.0.join("config")), config_before);
    assert_eq!(tree(&b.fixture.0.join("state")), state_before);
    assert_eq!(b.sql(&restored, state_query), restored_before);
    assert_eq!(read_only(&b, &restored, &query), expected);
    assert!(!b_root.join(".local").exists());
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn previous_boot_recovery_restores_registered_access() {
    use project_slug::{init, with_launch};

    let device = Device::new("trial");
    let root = device.fixture.dir("workspace");
    let id = init(&device, &root);
    let state = device.fixture.0.join("state/hive/workspaces").join(&id);
    let record = state.join("server.json");
    let native = root.join("db/.dolt/sql-server.info");
    let recover = [
        "workspace",
        "recover",
        "--previous-boot",
        "--workspace",
        path(&root),
    ];

    // Capture the real private records, then let the fixture stop the server
    // through the verified lifecycle before simulating the change of boot.
    let saved = device.fixture.dir("saved");
    let (run, identity) = with_launch(&device, &root, |_, launch| {
        device.error(&device.repo, &recover, 7, "AUTHORITY_UNVERIFIED");
        let password = Path::new(launch["reader_password_file"].as_str().unwrap());
        let run = password.parent().unwrap();
        fs::copy(&record, saved.join("server.json")).unwrap();
        fs::copy(&native, saved.join("sql-server.info")).unwrap();
        fs::copy(run.join("server-config.yaml"), saved.join("config")).unwrap();
        (run.to_owned(), launch["committed_identity"].clone())
    });
    DirBuilder::new().mode(0o700).create(&run).unwrap();
    fs::copy(saved.join("config"), run.join("server-config.yaml")).unwrap();
    fs::copy(saved.join("sql-server.info"), &native).unwrap();
    fs::copy(saved.join("server.json"), &record).unwrap();
    let mut server: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    server["boot_id"] = json!("01900000-0000-4000-8000-000000000001");
    fs::write(&record, server.to_string()).unwrap();

    for command in ["status", "doctor"] {
        let args = ["workspace", command, "--workspace", path(&root)];
        let failed = device.error(&device.repo, &args, 7, "AUTHORITY_UNVERIFIED");
        assert!(
            failed["error"]["message"]
                .as_str()
                .unwrap()
                .contains("--previous-boot")
        );
    }
    let result = device.hive(&device.repo, &recover, 0);
    assert_eq!(result["data"]["outcome"], "previous_boot");
    assert!(!record.exists() && !run.exists() && native.is_file());
    with_launch(&device, &root, |_, launch| {
        assert_eq!(launch["committed_identity"], identity);
        let areas = device.hive(
            &device.repo,
            &["area", "tree", "--workspace", path(&root)],
            0,
        );
        assert_eq!(areas["context"]["workspace_id"], id);
        assert_eq!(areas["context"]["db_commit"], identity["dolt_commit"]);
    });
}

#[path = "draft.rs"]
mod draft;
#[path = "first_ready.rs"]
mod first_ready;
#[path = "project_slug.rs"]
mod project_slug;
#[path = "readiness.rs"]
mod readiness;
#[path = "record_handoff.rs"]
mod record_handoff;
#[path = "sync.rs"]
mod sync;
#[path = "task_migration.rs"]
mod task_migration;
#[path = "task_storage.rs"]
mod task_storage;

#[path = "development.rs"]
mod development;
