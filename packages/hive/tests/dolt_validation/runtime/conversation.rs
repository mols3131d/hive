use super::*;
use serde_json::json;

const BODY: &str = "\r\n# Synthetic 기록\r\nprivate-conversation-alpha\nNo final newline";
const OTHER: &str = "private-conversation-beta";

struct Workspace {
    fixture: Option<Fixture>,
    root: PathBuf,
    state_home: PathBuf,
    state: PathBuf,
    work_root: PathBuf,
    settings: PathBuf,
    id: String,
    binary: PathBuf,
}

impl Workspace {
    fn new(id: String, active: &str, retired: &str) -> Self {
        let fixture = Fixture::initialize(&format!(
            "{}\nINSERT INTO bots VALUES
            ('{active}', 'active', 'Synthetic active Queen', '{active}', NULL),
            ('{retired}', 'retired', 'Synthetic retired Queen', '{retired}', '2026-01-01');",
            empty_seed_sql(CASE_INSENSITIVE).replace(&super::id(1), &id)
        ));
        let root = fixture.root.join("workspace");
        let state_home = fixture.root.join("state");
        let state = state_home.join("hive/v2/workspaces").join(&id);
        register_fixture_with_id(&fixture, &root, &state, &id);
        let work_root = fixture.root.join("work-root");
        let settings = work_root.join(".local/hive/hive.yml");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(
            &settings,
            json!({
                "version": 1, "work_root": work_root, "workspace": root, "workspace_id": id,
                "area_id": super::id(90), "project_id": super::id(91),
            })
            .to_string(),
        )
        .unwrap();
        let binary = std::env::var_os("HIVE_RUNTIME_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into())
            .into();
        Self {
            fixture: Some(fixture),
            root,
            state_home,
            state,
            work_root,
            settings,
            id,
            binary,
        }
    }

    fn cli(&self) -> Command {
        let home = self.fixture.as_ref().unwrap().root.join("home");
        let mut cli = Command::new(&self.binary);
        cli.env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", &self.state_home)
            .current_dir(&self.work_root)
            .arg("--json");
        cli
    }

    fn workspace_command(&self) -> Command {
        let mut cli = self.cli();
        cli.arg("--workspace").arg(&self.root).arg("workspace");
        cli
    }

    fn start(&self, port: &str) {
        report(
            self.workspace_command()
                .args(["start", "--port", port, "--dolt-bin"])
                .arg(&self.fixture.as_ref().unwrap().dolt)
                .output()
                .unwrap(),
            None,
            &[],
        );
    }

    fn stop(&self) {
        report(
            self.workspace_command().arg("stop").output().unwrap(),
            None,
            &[],
        );
    }

    fn invoke(&self, args: &[&str]) -> Output {
        self.cli().arg("conversation").args(args).output().unwrap()
    }

    fn explicit(&self, port: &str, args: &[&str]) -> Output {
        let (user, password) = fixture_credentials(&self.state, "reader");
        self.cli()
            .env("HIVE_DOLT_USER", user)
            .env("HIVE_DOLT_PASSWORD", password)
            .arg("--workspace")
            .arg(&self.root)
            .arg("conversation")
            .args(args)
            .args([
                "--workspace-id",
                &self.id,
                "--database",
                "db",
                "--port",
                port,
            ])
            .output()
            .unwrap()
    }

    fn secrets(&self) -> Vec<String> {
        ["reader", "writer"]
            .into_iter()
            .flat_map(|role| {
                let (user, password) = fixture_credentials(&self.state, role);
                [user, password.trim().to_owned()]
            })
            .collect()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if self.state.join("server.json").exists()
            && !self
                .workspace_command()
                .arg("stop")
                .status()
                .is_ok_and(|status| status.success())
        {
            std::mem::forget(self.fixture.take());
        }
    }
}

fn report(output: Output, error: Option<&str>, secrets: &[String]) -> Value {
    let response =
        String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    for secret in secrets {
        assert!(
            !response.contains(secret),
            "Response exposed synthetic private data"
        );
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.success(), error.is_none(), "{report}");
    if let Some(code) = error {
        assert_eq!(report["error"]["code"], code, "{report}");
    }
    report
}

fn tree(path: &Path) -> Vec<(PathBuf, u32, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    fn collect(root: &Path, path: &Path, found: &mut Vec<(PathBuf, u32, Option<Vec<u8>>)>) {
        let metadata = fs::symlink_metadata(path).unwrap();
        let body = metadata.is_file().then(|| fs::read(path).unwrap());
        found.push((
            path.strip_prefix(root).unwrap().to_owned(),
            metadata.mode(),
            body,
        ));
        if metadata.is_dir() {
            for child in fs::read_dir(path).unwrap() {
                collect(root, &child.unwrap().path(), found);
            }
        }
    }
    collect(path, path, &mut found);
    found.sort_unstable();
    found
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn configured_conversation_pairs_runtime_and_private_storage() {
    let active = id(15);
    let retired = id(16);
    let first = Workspace::new(id(1), &active, &retired);
    let second = Workspace::new(id(2), &active, &retired);
    let reserve = || TcpListener::bind((HOST, 0)).unwrap();
    let listeners = [reserve(), reserve(), reserve()];
    let [port, foreign_port, restart_port] = listeners
        .each_ref()
        .map(|listener| listener.local_addr().unwrap().port().to_string());
    drop(listeners);
    first.start(&port);
    second.start(&foreign_port);

    let mut secrets = first.secrets();
    secrets.extend(second.secrets());
    let mut redacted = secrets.clone();
    redacted.extend(["private-conversation-alpha".to_owned(), OTHER.to_owned()]);

    let mut first_reader = connect_owned(&first.state, &port, "reader");
    let mut second_reader = connect_owned(&second.state, &foreign_port, "reader");
    let baseline = [
        storage_state(&mut first_reader),
        storage_state(&mut second_reader),
    ];
    let files = first.work_root.join("files");
    fs::create_dir(&files).unwrap();
    let source = files.join("input.md");
    fs::write(&source, BODY).unwrap();
    let source = source.to_str().unwrap();
    let other_source = second.work_root.join("input.md");
    fs::write(&other_source, OTHER).unwrap();

    let import = [
        "import",
        "--bot",
        &active,
        "--file",
        source,
        "--session-ref",
        "fixture",
    ];
    let imported = report(first.invoke(&import), None, &redacted);
    let conversation = imported["data"]["conversation_id"].as_str().unwrap();
    let mut stdin = first
        .cli()
        .args([
            "conversation",
            "import",
            "--bot",
            &active,
            "--stdin",
            "--session-ref",
            "fixture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    stdin
        .stdin
        .take()
        .unwrap()
        .write_all(BODY.as_bytes())
        .unwrap();
    let repeated = report(stdin.wait_with_output().unwrap(), None, &redacted);
    assert_ne!(
        imported["data"]["conversation_id"],
        repeated["data"]["conversation_id"]
    );
    let other = report(
        second.explicit(
            &foreign_port,
            &[
                "import",
                "--bot",
                &active,
                "--file",
                other_source.to_str().unwrap(),
            ],
        ),
        None,
        &redacted,
    );
    let other_id = other["data"]["conversation_id"].as_str().unwrap();

    let list = ["list", "--bot", &active];
    let listed = report(first.invoke(&list), None, &redacted);
    let second_list = report(second.invoke(&list), None, &redacted);
    assert_eq!(second_list["data"]["items"][0]["conversation_id"], other_id);
    assert_eq!(listed["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        listed["data"],
        report(first.explicit(&port, &list), None, &redacted)["data"]
    );
    let show = ["show", "--bot", &active, "--id", conversation];
    let shown = report(first.invoke(&show), None, &secrets);
    assert_eq!(shown["data"]["body"], BODY);
    assert_eq!(shown, report(first.explicit(&port, &show), None, &secrets));
    assert_eq!(shown["context"]["db_commit"], baseline[0].0);

    let destination = files.join("export.md");
    let export = [
        "export",
        "--bot",
        &active,
        "--id",
        conversation,
        "--destination",
        destination.to_str().unwrap(),
    ];
    report(first.invoke(&export), None, &redacted);
    assert_eq!(fs::read(&destination).unwrap(), BODY.as_bytes());
    assert_eq!(fs::metadata(&destination).unwrap().mode() & 0o777, 0o600);
    let explicit_dest = files.join("explicit.md");
    let mut explicit_export = export;
    explicit_export[6] = explicit_dest.to_str().unwrap();
    report(first.explicit(&port, &explicit_export), None, &redacted);
    assert_eq!(fs::read(explicit_dest).unwrap(), BODY.as_bytes());

    let history = first.root.join("conversations/bots").join(&retired);
    fs::DirBuilder::new().mode(0o700).create(&history).unwrap();
    let retired_file = history.join(format!("{conversation}.md"));
    let active_file = first
        .root
        .join("conversations/bots")
        .join(&active)
        .join(format!("{conversation}.md"));
    assert_eq!(fs::metadata(&active_file).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(active_file.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    let archived = fs::read_to_string(&active_file)
        .unwrap()
        .replace(&active, &retired)
        .replacen("\"bot_slug\":\"active\"", "\"bot_slug\":\"retired\"", 1);
    fs::write(&retired_file, archived).unwrap();
    fs::set_permissions(retired_file, fs::Permissions::from_mode(0o600)).unwrap();
    let retired_list = report(first.invoke(&["list", "--bot", &retired]), None, &redacted);
    assert_eq!(
        retired_list["data"]["items"][0]["conversation_id"],
        conversation
    );
    let retired_show = report(
        first.invoke(&["show", "--bot", &retired, "--id", conversation]),
        None,
        &secrets,
    );
    assert_eq!(retired_show["data"]["body"], BODY);
    let retired_destination = files.join("retired.md");
    let mut retired_export = export;
    retired_export[2] = &retired;
    retired_export[6] = retired_destination.to_str().unwrap();
    report(first.invoke(&retired_export), None, &redacted);
    assert_eq!(fs::read(retired_destination).unwrap(), BODY.as_bytes());

    let page = report(
        first.invoke(&["list", "--bot", &active, "--limit", "1"]),
        None,
        &redacted,
    );
    let cursor = page["data"]["next_cursor"].as_str().unwrap();
    let continuation = ["list", "--bot", &active, "--limit", "1", "--cursor", cursor];
    let next = report(first.invoke(&continuation), None, &redacted);
    assert_ne!(next["data"]["items"][0], page["data"]["items"][0]);
    let copy = first.root.with_file_name("inactive-copy");
    let copy_queen = copy.join("conversations/bots").join(&active);
    fs::create_dir_all(&copy_queen).unwrap();
    fs::copy(
        first.root.join("hive-workspace.yml"),
        copy.join("hive-workspace.yml"),
    )
    .unwrap();
    fs::copy(
        &active_file,
        copy_queen.join(active_file.file_name().unwrap()),
    )
    .unwrap();
    let (user, password) = fixture_credentials(&first.state, "reader");
    let inspect_copy = || {
        let mut cli = first.cli();
        cli.env("HIVE_DOLT_USER", &user)
            .env("HIVE_DOLT_PASSWORD", &password)
            .arg("--workspace")
            .arg(&copy)
            .arg("conversation")
            .args(show)
            .args([
                "--workspace-id",
                &first.id,
                "--database",
                "db",
                "--port",
                &port,
            ]);
        cli
    };
    assert_eq!(
        report(inspect_copy().output().unwrap(), None, &secrets)["data"]["body"],
        BODY
    );
    let refused_copy = inspect_copy()
        .arg("--work-root")
        .arg(&first.work_root)
        .output()
        .unwrap();
    report(refused_copy, Some("AUTHORITY_UNVERIFIED"), &redacted);

    let saved = || {
        [
            fs::read(&first.settings).unwrap(),
            fs::read(&second.settings).unwrap(),
        ]
    };
    let private = || {
        [
            tree(&first.root.join("conversations")),
            tree(&second.root.join("conversations")),
        ]
    };
    let before = (saved(), private(), tree(&files));
    let refused_destination = files.join("refused.md");
    let mut refused_export = export;
    refused_export[6] = refused_destination.to_str().unwrap();
    for (args, code) in [
        (
            [list.as_slice(), &["--port", &foreign_port]].concat(),
            "AUTHORITY_UNVERIFIED",
        ),
        (
            [show.as_slice(), &["--workspace-id", &second.id]].concat(),
            "AUTHORITY_UNVERIFIED",
        ),
        (
            [import.as_slice(), &["--port", &foreign_port]].concat(),
            "AUTHORITY_UNVERIFIED",
        ),
        (
            [refused_export.as_slice(), &["--database", "foreign"]].concat(),
            "AUTHORITY_UNVERIFIED",
        ),
        (
            vec!["show", "--bot", &active, "--id", other_id],
            "NOT_FOUND",
        ),
        (vec!["list", "--bot", &id(99)], "NOT_FOUND"),
        (
            vec!["import", "--bot", &retired, "--file", source],
            "NOT_FOUND",
        ),
        (export.to_vec(), "ALREADY_EXISTS"),
    ] {
        report(first.invoke(&args), Some(code), &redacted);
    }
    assert_eq!(before, (saved(), private(), tree(&files)));
    assert_eq!(
        baseline,
        [
            storage_state(&mut first_reader),
            storage_state(&mut second_reader)
        ]
    );

    drop(first_reader);
    first.stop();
    for args in [list.as_slice(), &show, &import, &refused_export] {
        report(first.invoke(args), Some("AUTHORITY_UNVERIFIED"), &redacted);
    }
    assert_eq!(before, (saved(), private(), tree(&files)));
    assert!(!first.state.join("server.json").exists());
    first.start(&restart_port);
    redacted.extend(first.secrets());
    let mut restarted = connect_owned(&first.state, &restart_port, "reader");
    assert_eq!(
        baseline,
        [
            storage_state(&mut restarted),
            storage_state(&mut second_reader)
        ]
    );
    assert_eq!(report(first.invoke(&list), None, &redacted), listed);
    let configured_root = first.work_root.to_str().unwrap();
    let asserted = [
        show.as_slice(),
        &["--work-root", configured_root, "--port", &restart_port],
    ]
    .concat();
    assert_eq!(
        report(first.invoke(&asserted), None, &first.secrets()),
        shown
    );
    report(first.invoke(&continuation), Some("STALE_CURSOR"), &redacted);
    report(
        first.invoke(&[list.as_slice(), &["--port", &port]].concat()),
        Some("AUTHORITY_UNVERIFIED"),
        &redacted,
    );
    assert_eq!(before, (saved(), private(), tree(&files)));
    first.stop();
    second.stop();
}
