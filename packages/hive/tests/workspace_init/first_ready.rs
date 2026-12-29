//! Installed CLI path from an empty workspace to the agent's first task.
use super::*;
use project_slug::{init, with_running};

const READY: &[&str] = &["--agent", "task", "ready"];
const VERIFY: &[&str] = &["config", "show", "--scope", "work-root", "--verify-runtime"];

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

// Keep the exact preview inputs and review ID across process and runtime restarts.
pub(super) struct Request {
    args: Vec<String>,
    review_id: String,
    request_id: String,
}

impl Request {
    pub(super) fn preview(device: &Device, workspace: &Path, change: &[&str]) -> Self {
        let request_id = fs::read_to_string("/proc/sys/kernel/random/uuid")
            .unwrap()
            .trim()
            .to_owned();
        let args = [
            &["--workspace", path(workspace)][..],
            change,
            &["--actor", "trial-planner", "--request-id", &request_id],
        ]
        .concat();
        let report = device.hive(&device.repo, &[&args[..], &["--preview"]].concat(), 0);
        let preview = &report["data"];
        assert_eq!(preview["outcome"], "preview");
        assert_eq!(preview["request"]["binding"]["request_id"], request_id);
        Self {
            args: args.into_iter().map(str::to_owned).collect(),
            review_id: text(&preview["review_id"]).to_owned(),
            request_id,
        }
    }

    pub(super) fn decide(&self, device: &Device, decision: &str, exit: i32) -> Value {
        let mut args = self.args.iter().map(String::as_str).collect::<Vec<_>>();
        args.extend(["--review-id", &self.review_id, "--decision", decision]);
        if decision == "allow" {
            args.extend([
                "--authorization",
                &self.request_id,
                "--evidence-id",
                &self.request_id,
                "--evidence-revision",
                "r1",
                "--source-ref",
                "trial",
                "--issuer-ref",
                "trial-operator",
                "--valid-from",
                "2020-01-01T00:00:00Z",
                "--expires-at",
                "2099-01-01T00:00:00Z",
            ]);
        }
        device.hive(&device.repo, &args, exit)
    }

    pub(super) fn confirm(&self, device: &Device) -> Value {
        let response = self.decide(device, "allow", 0);
        assert_eq!(response["data"]["outcome"], "confirmed");
        response["data"].clone()
    }
}

fn attach(device: &Device, workspace: &Path, id: &str, area: &str, project: &str) {
    let config = device.fixture.0.join("config/hive");
    fs::create_dir_all(&config).unwrap();
    let file = config.join("scope-bindings.yml");
    let binding = format!(
        "version: 1\nworkspaces:\n  - alias: trial\n    workspace_id: {id}\n    root: \"{}\"\n",
        path(workspace)
    );
    let setup = [
        "config",
        "setup",
        "--work-root",
        path(&device.repo),
        "--workspace-slug",
        "trial",
        "--area",
        area,
        "--project",
        project,
    ];
    // A second workspace claiming the same local alias must fail before publication.
    let conflict = format!(
        "{binding}  - alias: trial\n    workspace_id: {ABSENT}\n    root: /other-workspace\n"
    );
    fs::write(&file, conflict).unwrap();
    let before = tree(&config);
    device.error(&device.repo, &setup, 2, "INVALID_CONFIG");
    assert_eq!(tree(&config), before);
    fs::write(&file, binding).unwrap();
    device.hive(&device.repo, &setup, 0);
}

#[test]
#[ignore = "requires pinned Dolt, native Git, Bash, local TCP and Linux pidfds"]
fn first_ready_issue_survives_interruption_and_restart() {
    let device = Device::new("external");
    let repo = &device.repo;
    fs::write(repo.join("tracked"), "original").unwrap();
    checked(device.command(&device.git, repo).args(["add", "tracked"]));
    fs::write(repo.join("untracked"), "private").unwrap();
    fs::write(repo.join(".git/hooks/pre-commit"), "#!/bin/sh\nexit 1\n").unwrap();
    let before = tree(repo);

    let workspace = device.fixture.dir("workspace");
    let run = |args: &[&str]| device.hive(repo, args, 0);
    let prepare = |args: &[&str]| Request::preview(&device, &workspace, args);
    let write = |args: &[&str]| prepare(args).confirm(&device)["result"].clone();
    run(&["workspace", "doctor", "--target", path(&workspace)]);
    let id = init(&device, &workspace);
    let list = |domain| run(&["--workspace", path(&workspace), domain, "list"]);
    let (area, project, create) = with_running(&device, &workspace, |_| {
        let initial = list("area");
        assert_eq!(initial["data"]["items"], json!([]));
        assert_eq!(list("project")["data"]["items"], json!([]));
        let area_args = ["area", "create", "--slug", "trial", "--name", "Trial"];
        let denied = prepare(&area_args).decide(&device, "deny", 7);
        assert_eq!(denied["error"]["code"], "AUTHORITY_UNVERIFIED");
        let after_denial = list("area");
        assert_eq!(after_denial["data"]["items"], json!([]));
        assert_eq!(
            after_denial["context"]["db_commit"],
            initial["context"]["db_commit"]
        );
        let area = write(&area_args);
        let project = write(&["project", "create", "--name", "Trial"]);
        let area_id = text(&area["area_id"]);
        let project_id = text(&project["project_id"]);
        attach(&device, &workspace, &id, area_id, project_id);
        let saved = run(VERIFY);
        assert_eq!(saved["data"]["workspace_id"], id);
        assert_eq!(saved["data"]["work_root"], path(repo));
        assert_eq!(saved["data"]["area_id"], area_id);
        assert_eq!(saved["data"]["project_id"], project_id);
        assert_eq!(
            saved["data"]["verification"]["scope_membership"],
            "verified"
        );
        assert_eq!(run(READY)["data"]["items"], json!([]));
        assert_eq!(run(&["task", "list"])["data"]["items"], json!([]));

        // Simulate losing the create result before the next step.
        let create = prepare(&[
            "task",
            "create",
            "--builtin",
            "hivetask-rpi-lite",
            "--area",
            area_id,
            "--type",
            "task",
            "--title",
            "Check sample total",
        ]);
        create.confirm(&device);
        (area, project, create)
    });
    let area_id = text(&area["area_id"]);
    let project_id = text(&project["project_id"]);
    let attachment = tree(&device.fixture.0.join("config"));
    let (issue, selected) = with_running(&device, &workspace, |_| {
        for (domain, expected) in [("area", area_id), ("project", project_id)] {
            let rows = list(domain);
            assert_eq!(rows["data"]["items"].as_array().unwrap().len(), 1);
            assert_eq!(rows["data"]["items"][0]["id"], expected);
        }
        let before_retry = run(VERIFY);
        let replay = create.decide(&device, "allow", 0);
        assert_eq!(replay["data"]["outcome"], "replayed");
        assert_eq!(
            replay["data"]["confirmed_commit"],
            before_retry["data"]["dolt_commit"]
        );
        assert_eq!(
            run(VERIFY)["data"]["dolt_commit"],
            before_retry["data"]["dolt_commit"]
        );
        let issue = &replay["data"]["result"];
        let issue_id = text(&issue["task_id"]);
        let shown = run(&["task", "show", issue_id]);
        assert_eq!(shown["data"]["task"]["status"], "backlog");
        assert_eq!(
            shown["data"]["projects"],
            json!({"items": [], "truncated": false})
        );
        assert_eq!(run(&["task", "list"])["data"]["items"], json!([]));
        let expected = |rev: &Value| format!("{issue_id}={}", text(rev));
        let criteria = device.fixture.0.join("criteria.md");
        fs::write(&criteria, "The sample total equals 42.\n").unwrap();
        let edited = write(&[
            "task",
            "update",
            issue_id,
            "--area",
            area_id,
            "--if-match",
            &expected(&issue["task_revision"]),
            "--acceptance-file",
            path(&criteria),
        ]);
        let project = run(&["project", "show", project_id]);
        let revision = text(&project["data"]["project"]["revision"]);
        let stale = expected(&edited["task_revision"]);
        let linked = write(&[
            "project",
            "add-task",
            project_id,
            issue_id,
            "--area",
            area_id,
            "--if-match",
            &format!("{project_id}={revision}"),
            "--if-match",
            &stale,
        ]);
        let linked_issue = run(&["task", "show", issue_id]);
        assert_eq!(
            linked_issue["data"]["task"]["acceptance_criteria"],
            "The sample total equals 42.\n"
        );
        assert_eq!(
            linked_issue["data"]["projects"]["items"],
            json!([project_id])
        );
        assert_eq!(
            linked_issue["data"]["task"]["revision"],
            linked["membership"]["task_revision"]
        );
        let backlog = run(&["task", "list", "--status", "backlog"]);
        assert_eq!(backlog["data"]["items"][0]["id"], issue_id);
        assert_eq!(run(READY)["data"]["items"], json!([]));
        assert_eq!(run(&["task", "blocked"])["data"]["items"], json!([]));
        let select = |pair: &str| {
            prepare(&[
                "task",
                "select",
                issue_id,
                "--area",
                area_id,
                "--if-match",
                pair,
            ])
        };
        let refused = select(&stale).decide(&device, "allow", 5);
        assert_eq!(refused["error"]["code"], "STALE_REVISION");
        assert_eq!(
            run(VERIFY)["data"]["dolt_commit"],
            backlog["context"]["db_commit"]
        );
        let selected = select(&expected(&linked["membership"]["task_revision"])).confirm(&device);
        (issue_id.to_owned(), selected)
    });

    with_running(&device, &workspace, |_| {
        let saved = run(VERIFY);
        assert_eq!(saved["data"]["dolt_commit"], selected["confirmed_commit"]);
        let shell = device
            .command(Path::new("/bin/bash"), repo)
            .args([
                "--noprofile",
                "--norc",
                "-c",
                r#"exec "$1" --json --agent task ready"#,
                "bash",
                path(&device.binary),
            ])
            .output()
            .unwrap();
        let ready = response(shell, 0);
        assert_eq!(ready["context"]["workspace_id"], id);
        assert_eq!(ready["context"]["db_commit"], selected["confirmed_commit"]);
        assert_eq!(
            ready["context"]["scope"]["id"],
            json!({"area": area_id, "project": project_id})
        );
        let items = ready["data"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], issue);
        assert_eq!(items[0]["status"], "todo");
        assert_eq!(items[0]["revision"], selected["result"]["task_revision"]);

        // A second Project with the same display name cannot replace the selection.
        let other = write(&["project", "create", "--name", "Trial"]);
        let other_id = text(&other["project_id"]);
        assert_ne!(other_id, project_id);
        for target in [project_id, other_id] {
            device.error(
                repo,
                &[
                    "config",
                    "setup",
                    "--workspace-slug",
                    "trial",
                    "--area",
                    "trial",
                    "--project",
                    target,
                ],
                5,
                "ALREADY_EXISTS",
            );
        }
        let wrong = run(&["--agent", "task", "ready", "--project", other_id]);
        assert_eq!(wrong["context"]["scope"]["id"]["project"], other_id);
        assert_eq!(wrong["data"]["items"], json!([]));
        assert!(!wrong.to_string().contains(&issue));
        device.error(
            repo,
            &["task", "ready", "--all", "--area", area_id],
            2,
            "AMBIGUOUS_SCOPE",
        );
        assert_eq!(run(READY)["data"]["items"], ready["data"]["items"]);

        write(&[
            "task",
            "update",
            &issue,
            "--area",
            area_id,
            "--if-match",
            &format!("{issue}={}", text(&items[0]["revision"])),
            "--hold",
            "Private reason",
        ]);
        assert_eq!(run(READY)["data"]["items"], json!([]));
        let blocked = run(&["--agent", "task", "blocked"]);
        assert_eq!(blocked["data"]["items"][0]["id"], issue);
        assert_eq!(blocked["data"]["items"][0]["reasons"], json!(["HOLD"]));
        assert!(!blocked.to_string().contains("Private reason"));
    });
    assert_eq!(tree(&device.fixture.0.join("config")), attachment);
    assert_eq!(tree(repo), before);
}
