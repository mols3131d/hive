//! Every invocation is a fresh process. Only the synthetic host supplies
//! per-request evidence. No agent decision flags or live user state.
use super::*;
use project_slug::{init, with_running};

const ACTOR: &str = "synthetic-author";
const AGENT: &[&str] = &["--agent"];

fn seed(device: &Device, root: &Path) -> String {
    let id = init(device, root);
    device.sql(root,&format!(
        "INSERT INTO areas (id, slug, name, revision) VALUES
         ('{AREA}','one','One','{REV}'), ('{OTHER_AREA}','two','Two','{REV}');
         INSERT INTO projects (id, name, status, revision)
         VALUES ('{PROJECT}', 'Synthetic project', 'active','{REV}');
         INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at)
         VALUES ('{ISSUE}',1,'{AREA}','Original','task','todo','First','{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO project_issues VALUES ('{PROJECT}', '{ISSUE}');
         UPDATE workspace_counters SET next_value = 2 WHERE name = 'issue_number';
         CALL DOLT_COMMIT('-am','Seed drafts','--author','Synthetic <fixture@example.invalid>');"
    ));
    id
}

fn connect(d: &Device, cwd: &Path, root: &Path, id: &str, port: &str) {
    d.bindings(root, id, "trial", "kit");
    d.hive(
        cwd,
        &[
            "config",
            "setup",
            "--workspace-slug",
            "trial",
            "--workspace-id",
            id,
            "--database",
            "db",
            "--port",
            port,
            "--area",
            AREA,
            "--project",
            PROJECT,
        ],
        0,
    );
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("{value}"))
}

struct File {
    path: PathBuf,
    request: String,
}

impl File {
    fn new_lite_task(d: &Device, cwd: &Path, title: &str) -> Self {
        Self::open(
            d,
            cwd,
            &[
                "new",
                "task",
                "--builtin",
                "hivetask-rpi-lite",
                "--title",
                title,
            ],
        )
    }

    fn open(d: &Device, cwd: &Path, args: &[&str]) -> Self {
        let out = d.hive(cwd, &[&["draft"][..], args].concat(), 0);
        let file = cwd.join(text(&out["data"]["path"]));
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        Self {
            path: file,
            request: text(&out["data"]["request_id"]).to_owned(),
        }
    }

    fn edit(&self, change: impl FnOnce(&mut Value), body: &str) {
        let source = fs::read_to_string(&self.path).unwrap();
        let mut header: Value = serde_json::from_str(
            source
                .strip_prefix("---\n")
                .unwrap()
                .split_once("\n---\n")
                .unwrap()
                .0,
        )
        .unwrap();
        change(&mut header);
        fs::write(&self.path, format!("---\n{header}\n---\n{body}")).unwrap();
    }

    fn item<'a>(&self, report: &'a Value) -> &'a Value {
        report["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["request_id"] == self.request)
            .unwrap_or_else(|| panic!("{report}"))
    }

    fn decision(&self, d: &Device, report: &Value, operation: &str, decision: &str) -> String {
        let item = self.item(report);
        assert!(matches!(text(&item["state"]), "add" | "edit"), "{item}");
        let mut binding = item["request"]["binding"].clone();
        assert_eq!(binding["operation"], operation, "{item}");
        assert_eq!(binding["request_id"], self.request);
        assert_eq!(binding["actor_ref"], ACTOR);
        let evidence = json!({
            "authorization_ref":"fixture-reviewed","evidence_id":"fixture-review","revision":"r1",
            "source_ref":"synthetic-host","issuer_ref":"fixture-reviewer","withdrawn":false,
            "valid_from":"2000-01-01T00:00:00Z","expires_at":"2099-01-01T00:00:00Z"
        });
        binding
            .as_object_mut()
            .unwrap()
            .extend(evidence.as_object().unwrap().clone());
        let path = d
            .fixture
            .0
            .join(format!("{}-{decision}.json", self.request));
        fs::write(
            &path,
            json!({"decision":decision,"evidence":binding}).to_string(),
        )
        .unwrap();
        format!("{}={}", self.request, path.display())
    }
}

fn status(d: &Device, cwd: &Path, caller: &[&str]) -> Value {
    d.hive(
        cwd,
        &[caller, &["draft", "status", "--actor", ACTOR]].concat(),
        0,
    )
}

fn apply(d: &Device, cwd: &Path, caller: &[&str], items: &[&str], exit: i32) -> Value {
    let mut args = [caller, &["draft", "apply", "--actor", ACTOR]].concat();
    for item in items {
        args.extend(["--item", item]);
    }
    let out = d.hive(cwd, &args, exit);
    let key = if exit == 0 { "data" } else { "context" };
    let results = &out[key]["items"];
    assert_eq!(results.as_array().unwrap().len(), items.len(), "{out}");
    results.clone()
}

fn issue(d: &Device, cwd: &Path, id: &str) -> Value {
    d.hive(cwd, &["task", "show", id], 0)["data"]["task"].clone()
}

// Reconstruct a pending request from the exact stored receipt after stop.
// Simulate a lost acknowledgment without interrupting the shared test runner.
fn lost_ack(d: &Device, root: &Path, id: &str) -> Value {
    let row = &d.sql(root, &format!(
        "SELECT kind, actor_ref, fingerprint, authorization_ref, base_commit,
          DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ') AS stamp, workflow_evidence_json AS evidence, result_json AS result
          FROM operation_receipts WHERE request_id = '{id}'"
    ))["rows"][0];
    let payload = json!([
        row["kind"],
        row["actor_ref"],
        row["fingerprint"],
        row["authorization_ref"],
        row["base_commit"],
        row["stamp"],
        row["evidence"],
        row["result"]
    ]);
    let result: Value = serde_json::from_str(text(&row["result"])).unwrap();
    let evidence: Value = serde_json::from_str(text(&row["evidence"])).unwrap();
    let mut intent = json!({
        "kind": row["kind"], "workspace_id": evidence.get("routine").unwrap_or(&evidence)["workspace_id"],
        "session_id": 4294967294u64, "request_id": id, "base_commit":row["base_commit"],
        "fingerprint":row["fingerprint"], "area_id":AREA,
        "receipt_digest":format!("{:x}", Sha256::digest(payload.to_string()))
    });
    match text(&row["kind"]) {
        "issue.create" => {
            intent["version"] = json!(2);
            intent["issue_id"] = result["issue_id"].clone();
        }
        "artifact.link-issue" => {
            intent["version"] = json!(3);
            intent["artifact_id"] = result["artifact_id"].clone();
        }
        other => panic!("Unexpected test operation {other}"),
    }
    intent
}

fn place_marker(state: &Path, intent: &Value) {
    let marker = state.join("pending-request.json");
    let server: Value =
        serde_json::from_slice(&fs::read(state.join("server.json")).unwrap()).unwrap();
    let mut intent = intent.clone();
    intent["launch_nonce"] = server["nonce"].clone();
    fs::write(&marker, intent.to_string()).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_mixed_decisions_retry_and_two_worktrees() {
    let d = Device::new("first");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let a = &d.repo;
    let b = &d.worktree("second");
    let (created, item) = with_running(&d, &root, |port| {
        connect(&d, a, &root, &workspace, port);
        seed_legacy_selection(b, &root, &workspace, AREA);
        verified_work_root_report(&d, b, &workspace, port);
        let first = File::open(&d, a, &["edit", "task", ISSUE]);
        assert_eq!(first.item(&status(&d, a, AGENT))["state"], "unchanged");
        assert_eq!(status(&d, b, AGENT)["data"]["items"], json!([]));
        let second = File::open(&d, b, &["edit", "task", ISSUE]);
        second.edit(|_| {}, "preserve this conflicting edit");
        let conflict = second.decision(&d, &status(&d, b, AGENT), "task.update", "allow");
        let preserved = fs::read(&second.path).unwrap();
        let renamed = first.path.with_file_name("renamed.md");
        first.edit(
            |h| {
                assert_eq!(h["version"], 2);
                assert_eq!(h["record"], "task");
                assert!(h.get("schema").is_none());
                h["title"] = json!("Edited");
                h["acceptance_criteria"] = json!("Compare both totals");
            },
            "# Changed\n",
        );
        fs::rename(&first.path, &renamed).unwrap();
        let new = File::open(&d, a, &["new", "artifact", "--title", "Report"]);
        new.edit(|_| {}, "# Report\n");
        let report = status(&d, a, AGENT);
        assert_eq!(
            first.item(&report)["changes"],
            json!(["title", "body", "acceptance_criteria"])
        );
        let edit = first.decision(&d, &report, "task.update", "allow");
        let report_item = new.decision(&d, &report, "artifact.create", "allow");
        let denied = first.decision(&d, &report, "task.update", "deny");
        let partial = apply(&d, a, AGENT, &[&denied, &report_item], 7);
        assert_eq!(partial[0]["error"]["code"], "AUTHORITY_UNVERIFIED");
        assert_eq!(partial[1]["outcome"], "confirmed");
        assert!(partial[1]["result"]["area_id"].is_null());
        assert_eq!(issue(&d, a, ISSUE)["revision"], REV);
        let retry = apply(&d, a, AGENT, &[&edit, &report_item], 0);
        assert_eq!(retry[0]["outcome"], "confirmed");
        assert_eq!(retry[1]["outcome"], "replayed");
        assert_eq!(retry[1]["confirmed_commit"], partial[1]["confirmed_commit"]);
        let saved = issue(&d, a, ISSUE);
        assert_eq!(saved["title"], "Edited");
        assert_eq!(saved["body"], "# Changed\n");
        assert_eq!(saved["acceptance_criteria"], "Compare both totals");
        assert_eq!(saved["status"], "todo");
        assert_eq!(first.item(&status(&d, a, AGENT))["state"], "recorded");
        assert_eq!(second.item(&status(&d, b, AGENT))["state"], "conflict");
        assert_eq!(
            apply(&d, b, AGENT, &[&conflict], 5)[0]["error"]["code"],
            "STALE_REVISION"
        );
        assert_eq!(fs::read(&second.path).unwrap(), preserved);
        fs::remove_file(renamed).unwrap();
        assert_eq!(issue(&d, b, ISSUE), saved);
        let next = File::new_lite_task(&d, b, "Next");
        let schema = json!({"name":"hivetask-rpi-lite","artifacts":["plan.md","result.md"],"skills":["hivetask-rpi-lite"]});
        next.edit(
            |h| {
                assert_eq!(h["version"], 2);
                assert_eq!(h["record"], "task");
                assert_eq!(h["schema"], schema);
                h["acceptance_criteria"] = json!("Verify it");
            },
            "One more",
        );
        let pending = status(&d, b, AGENT);
        let digest = |data: &str| format!("{:x}", Sha256::digest(data));
        let expected = json!([
            3,
            "issue.create",
            workspace,
            AREA,
            ACTOR,
            "task",
            "Next",
            digest("One more"),
            digest("Verify it"),
            [
                "hivetask-rpi-lite",
                ["plan.md", "result.md"],
                ["hivetask-rpi-lite"]
            ]
        ]);
        assert_eq!(
            next.item(&pending)["request"]["binding"]["fingerprint"],
            digest(&expected.to_string())
        );
        assert_eq!(next.item(&pending)["request"]["content"]["schema"], schema);
        assert!(next.path.starts_with(b.join(".local/hive/issues")));
        let create = next.decision(&d, &pending, "task.create", "allow");
        let reviewed = fs::read(&next.path).unwrap();
        next.edit(|h| h["acceptance_criteria"] = json!("Changed"), "One more");
        assert_eq!(
            apply(&d, b, AGENT, &[&create], 7)[0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        fs::write(&next.path, reviewed).unwrap();
        let created = apply(&d, b, AGENT, &[&create], 0);
        let id = text(&created[0]["result"]["task_id"]);
        let saved = issue(&d, b, id);
        assert_eq!(saved["acceptance_criteria"], "Verify it");
        assert_eq!(saved["schema"], schema);
        assert_eq!(saved["revision"], created[0]["result"]["task_revision"]);
        let replay = apply(&d, b, &[], &[&create], 0);
        assert_eq!(replay[0]["result"], created[0]["result"]);
        assert_eq!(replay[0]["outcome"], "replayed");
        assert_eq!(replay[0]["result"]["number"], 2);
        (created[0].clone(), create)
    });
    let state = d.fixture.0.join("state/hive/workspaces").join(&workspace);
    let intent = lost_ack(&d, &root, text(&created["request_id"]));
    with_running(&d, &root, |_| {
        place_marker(&state, &intent);
        let replay = apply(&d, b, AGENT, &[&item], 0);
        assert_eq!(replay[0]["outcome"], "replayed");
        assert_eq!(replay[0]["confirmed_commit"], created["confirmed_commit"]);
        assert!(!state.join("pending-request.json").exists());
    });
    assert_eq!(
        d.sql(&root, "SELECT COUNT(*) AS total FROM operation_receipts")["rows"][0]["total"],
        3
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_links_guard_both_ends_and_recover() {
    let d = Device::new("links");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = d.repo.clone();
    let state = d.fixture.0.join("state/hive/workspaces").join(&workspace);
    let marker = state.join("pending-request.json");
    let scope = format!("task:{ISSUE}");
    let area_scope = format!("area:{AREA}");
    let prepare = |d: &Device, port: &str| {
        connect(d, &cwd, &root, &workspace, port);
        let file = File::open(
            d,
            &cwd,
            &["new", "artifact", "--title", "Evidence", "--scope", &scope],
        );
        file.edit(|_| {}, "# Evidence\n");
        let request = file.decision(
            d,
            &status(d, &cwd, AGENT),
            "artifact.create-for-task",
            "allow",
        );
        assert_eq!(issue(d, &cwd, ISSUE)["revision"], REV);
        (file, request)
    };
    // The previous binary understands storage 4 but lacks INSERT on task_schemas.
    // Prepare both drafts with the current CLI and retry unchanged after stop/start.
    let prior = std::env::var_os("HIVE_PREVIOUS_TEST_BIN").map(|bin| {
        let old = Device {
            binary: bin.into(),
            ..d.clone()
        };
        with_running(&old, &root, |port| {
            let link = prepare(&d, port);
            let task = File::new_lite_task(&d, &cwd, "Grant check");
            let request = task.decision(&d, &status(&d, &cwd, AGENT), "task.create", "allow");
            let before = d.hive(&cwd, &["task", "show", ISSUE], 0);
            let failed = apply(&d, &cwd, &[], &[&request], 7);
            let error = &failed[0]["error"];
            assert_eq!(error["code"], "RUNTIME_UNAVAILABLE", "{failed}");
            let message = text(&error["message"]);
            assert!(message.contains("Task create writer grants"), "{message}");
            assert!(message.contains("workspace stop") && message.contains("workspace start"));
            assert!(!marker.exists());
            assert_eq!(d.hive(&cwd, &["task", "show", ISSUE], 0), before);
            (link, request)
        })
    });
    let (request, receipt, prior_item, denied) = with_running(&d, &root, |port| {
        let (file, request) = if let Some((link, retry)) = prior {
            let created = apply(&d, &cwd, &[], &[&retry], 0);
            assert_eq!(created[0]["outcome"], "confirmed");
            assert_eq!(created[0]["result"]["number"], 2);
            assert_eq!(issue(&d, &cwd, "#2")["schema"]["name"], "hivetask-rpi-lite");
            link
        } else {
            prepare(&d, port)
        };
        let deny = file.decision(
            &d,
            &status(&d, &cwd, AGENT),
            "artifact.create-for-task",
            "deny",
        );
        let blocked = apply(&d, &cwd, AGENT, &[&deny], 7);
        assert_eq!(blocked[0]["error"]["code"], "AUTHORITY_UNVERIFIED");
        assert_eq!(issue(&d, &cwd, ISSUE)["revision"], REV);
        let stale = File::open(
            &d,
            &cwd,
            &["new", "artifact", "--title", "Stale", "--scope", &scope],
        );
        let stale_request = stale.decision(
            &d,
            &status(&d, &cwd, AGENT),
            "artifact.create-for-task",
            "allow",
        );
        let created = apply(&d, &cwd, AGENT, &[&request], 0);
        let result = &created[0]["result"];
        let id = text(&result["artifact_id"]);
        let new_revision = &issue(&d, &cwd, ISSUE)["revision"];
        assert_ne!(new_revision, REV);
        assert_eq!(result["target_revision"], *new_revision);
        assert_eq!(result["task_id"], ISSUE);
        assert_eq!(
            apply(&d, &cwd, AGENT, &[&stale_request], 5)[0]["error"]["code"],
            "STALE_REVISION"
        );
        assert_eq!(
            apply(&d, &cwd, AGENT, &[&request], 0)[0]["outcome"],
            "replayed"
        );
        d.error(
            &cwd,
            &["draft", "edit", "artifact", id],
            7,
            "AUTHORITY_UNVERIFIED",
        );
        let update = File::open(&d, &cwd, &["edit", "artifact", id, "--scope", &scope]);
        assert!(
            fs::read_to_string(&update.path)
                .unwrap()
                .ends_with("# Evidence\n")
        );
        update.edit(|_| {}, "# Revision\n");
        let save = update.decision(
            &d,
            &status(&d, &cwd, AGENT),
            "artifact.update-for-task",
            "allow",
        );
        assert_eq!(
            apply(&d, &cwd, AGENT, &[&save], 0)[0]["outcome"],
            "confirmed"
        );
        assert_eq!(issue(&d, &cwd, ISSUE)["revision"], *new_revision);
        let show = d.hive(&cwd, &["artifact", "show", id, "--scope", &scope], 0);
        assert_eq!(show["data"]["artifact"]["body"], "# Revision\n");
        let change = File::open(&d, &cwd, &["edit", "artifact", id, "--scope", &scope]);
        change.edit(|h| h["link"] = Value::Null, "");
        assert_eq!(
            change.item(&status(&d, &cwd, AGENT))["error"]["code"],
            "INVALID_ARGUMENT"
        );
        let direct = File::open(
            &d,
            &cwd,
            &["new", "artifact", "--title", "Area", "--scope", &area_scope],
        );
        let standalone = File::open(&d, &cwd, &["new", "artifact", "--title", "Alone"]);
        let pending = status(&d, &cwd, AGENT);
        let area_request = direct.decision(&d, &pending, "artifact.create", "allow");
        let denied = direct.decision(&d, &pending, "artifact.create", "deny");
        let bare_request = standalone.decision(&d, &pending, "artifact.create", "allow");
        let saved = apply(&d, &cwd, AGENT, &[&area_request, &bare_request], 0);
        assert_eq!(saved[0]["result"]["area_id"], AREA);
        let bare = text(&saved[1]["result"]["artifact_id"]);
        let attach = File::open(&d, &cwd, &["edit", "artifact", bare]);
        attach.edit(
            |h| h["link"] = json!({"type":"task","id":ISSUE,"revision":new_revision}),
            "",
        );
        let pending = status(&d, &cwd, AGENT);
        assert_eq!(attach.item(&pending)["changes"], json!(["link"]));
        let add = attach.decision(&d, &pending, "artifact.link-task", "allow");
        let deny = attach.decision(&d, &pending, "artifact.link-task", "withdrawn");
        assert_eq!(
            apply(&d, &cwd, AGENT, &[&deny], 7)[0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        assert_eq!(issue(&d, &cwd, ISSUE)["revision"], *new_revision);
        let linked = apply(&d, &cwd, AGENT, &[&add], 0);
        assert_ne!(linked[0]["result"]["target_revision"], *new_revision);
        assert_eq!(linked[0]["result"]["artifact_id"], bare);
        assert_eq!(file.item(&status(&d, &cwd, AGENT))["state"], "recorded");
        (add, linked[0].clone(), save, denied)
    });
    assert_eq!(
        d.sql(&root, "SELECT COUNT(*) AS total FROM artifact_issues")["rows"][0]["total"],
        2
    );
    let id = text(&receipt["request_id"]);
    let intent = lost_ack(&d, &root, id);
    let pending = || place_marker(&state, &intent);
    with_running(&d, &root, |_| {
        pending();
        let replay = apply(&d, &cwd, AGENT, &[&request], 0);
        assert_eq!(replay[0]["outcome"], "replayed");
        assert_eq!(replay[0]["confirmed_commit"], receipt["confirmed_commit"]);
        assert!(!marker.exists());
        pending();
        let original = fs::read(&marker).unwrap();
        let mut bad: Value = serde_json::from_slice(&original).unwrap();
        bad["receipt_digest"] = json!("0".repeat(64));
        fs::write(&marker, bad.to_string()).unwrap();
        // A definite refusal comes first. The unresolved write must still
        // determine the exit status and prevent the last request from running.
        let args = [
            "draft",
            "apply",
            "--actor",
            ACTOR,
            "--item",
            &denied,
            "--item",
            &request,
            "--item",
            &prior_item,
        ];
        let report = d.hive(&cwd, &[AGENT, &args].concat(), 8);
        assert_eq!(report["error"]["code"], "COMMIT_UNCERTAIN");
        let items = &report["context"]["items"];
        assert_eq!(items.as_array().unwrap().len(), 3);
        assert_eq!(items[0]["error"]["code"], "AUTHORITY_UNVERIFIED");
        assert_eq!(items[1]["error"]["code"], "COMMIT_UNCERTAIN");
        assert_eq!(items[1]["outcome"], "uncertain");
        assert!(items[2].get("error").is_none());

        let output = d
            .command(&d.binary, &cwd)
            .args(["--format", "text"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(8));
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        let expected = [
            (&denied, "failed"),
            (&request, "uncertain"),
            (&prior_item, "not_attempted"),
        ];
        for (index, (selection, outcome)) in expected.into_iter().enumerate() {
            let (uuid, path) = selection.split_once('=').unwrap();
            assert_eq!(items[index]["request_id"], uuid);
            assert_eq!(items[index]["outcome"], outcome);
            assert!(
                diagnostic
                    .lines()
                    .any(|line| line == format!("{uuid} {outcome}")),
                "missing {uuid} {outcome} in {diagnostic:?}"
            );
            assert!(!diagnostic.contains(path));
            assert!(!report.to_string().contains(path));
        }
        for private in [
            ACTOR,
            "fixture-reviewer",
            "fixture-reviewed",
            "# Revision",
            "receipt_digest",
        ] {
            assert!(!diagnostic.contains(private));
            assert!(!report.to_string().contains(private));
        }
        assert_eq!(fs::read_to_string(&marker).unwrap(), bad.to_string());
        fs::write(&marker, original).unwrap();
    });
    let recovered = d.hive(
        &cwd,
        &[
            "workspace",
            "recover",
            "--workspace",
            path(&root),
            "--dolt-bin",
            path(&d.dolt),
        ],
        0,
    );
    assert_eq!(recovered["data"]["outcome"], "confirmed");
    assert!(!marker.exists());
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_scope_base_and_body_must_match_review() {
    let d = Device::new("scope");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let alternate = d.hive(
            cwd,
            &[
                "draft",
                "new",
                "task",
                "--builtin",
                "hivetask-rpi-lite",
                "--title",
                "Other",
                "--area",
                OTHER_AREA,
            ],
            0,
        );
        let blocked = status(&d, cwd, AGENT);
        assert_eq!(
            blocked["data"]["items"][0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        let valid = d.hive(
            cwd,
            &[
                "--agent",
                "draft",
                "status",
                "--actor",
                ACTOR,
                "--area",
                OTHER_AREA,
                "--work-root",
                path(cwd),
            ],
            0,
        );
        assert_eq!(
            valid["data"]["items"][0]["request"]["binding"]["area_id"],
            OTHER_AREA
        );
        assert_eq!(
            alternate["data"]["request_id"],
            valid["data"]["items"][0]["request_id"]
        );
        let file = File::open(&d, cwd, &["new", "artifact", "--title", "A"]);
        file.edit(|_| {}, "Initial");
        let create = file.decision(&d, &status(&d, cwd, AGENT), "artifact.create", "allow");
        file.edit(|_| {}, "Unexpected");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&create], 7)[0]["error"]["code"],
            "AUTHORITY_UNVERIFIED"
        );
        file.edit(|_| {}, "Initial");
        let result = apply(&d, cwd, AGENT, &[&create], 0);
        let id = text(&result[0]["result"]["artifact_id"]);
        let update = File::open(&d, cwd, &["edit", "artifact", id]);
        update.edit(|_| {}, "Second");
        let save = update.decision(&d, &status(&d, cwd, AGENT), "artifact.update", "allow");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&save], 0)[0]["outcome"],
            "confirmed"
        );
        let link = File::open(&d, cwd, &["edit", "artifact", id]);
        link.edit(
            |h| h["link"] = json!({"type":"area","id":AREA,"revision":REV}),
            "Second",
        );
        let reviewed = fs::read(&link.path).unwrap();
        let add = link.decision(&d, &status(&d, cwd, AGENT), "artifact.link-area", "allow");
        link.edit(
            |h| h["base"]["body_sha256"] = json!("0".repeat(64)),
            "Second",
        );
        let report = status(&d, cwd, AGENT);
        assert!(link.item(&report)["request"].is_null());
        assert_eq!(link.item(&report)["state"], "blocked");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&add], 2)[0]["error"]["code"],
            "INVALID_ARGUMENT"
        );
        let bare = d.hive(cwd, &["artifact", "show", id], 0);
        assert_eq!(bare["data"]["artifact"]["body"], "Second");
        fs::write(&link.path, reviewed).unwrap();
        let linked = apply(&d, cwd, AGENT, &[&add], 0);
        assert_ne!(linked[0]["result"]["target_revision"], REV);
        assert_eq!(linked[0]["result"]["area_id"], AREA);
        let area = format!("area:{AREA}");
        let scoped = File::open(&d, cwd, &["edit", "artifact", id, "--scope", &area]);
        scoped.edit(|_| {}, "Third");
        let save = scoped.decision(&d, &status(&d, cwd, AGENT), "artifact.update", "allow");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&save], 0)[0]["outcome"],
            "confirmed"
        );
        let updated = d.hive(cwd, &["artifact", "show", id, "--scope", &area], 0);
        assert_eq!(updated["data"]["artifact"]["body"], "Third");

        let large = File::new_lite_task(&d, cwd, "Large");
        large.edit(
            |h| h["acceptance_criteria"] = json!("More"),
            &"x".repeat(256 * 1024),
        );
        assert_eq!(
            large.item(&status(&d, cwd, AGENT))["error"]["code"],
            "CONTEXT_LIMIT"
        );
    });
    assert_eq!(
        d.sql(&root, "SELECT COUNT(*) AS total FROM operation_receipts")["rows"][0]["total"],
        4
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_unreadable_receipt_stops_an_approved_retry() {
    let d = Device::new("retry");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let (first, second, retry, next) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let first = File::open(&d, cwd, &["new", "artifact", "--title", "First"]);
        let second = File::open(&d, cwd, &["new", "artifact", "--title", "Second"]);
        let review = status(&d, cwd, AGENT);
        let retry = first.decision(&d, &review, "artifact.create", "allow");
        let next = second.decision(&d, &review, "artifact.create", "allow");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&retry], 0)[0]["outcome"],
            "confirmed"
        );
        (first, second, retry, next)
    });

    // Corrupt only the committed result in this stopped synthetic store.
    d.sql(&root, &format!(
        "UPDATE operation_receipts SET result_json = '[]' WHERE request_id = '{}';
         CALL DOLT_COMMIT('-am','Malformed receipt','--author','Synthetic <fixture@example.invalid>');",
        first.request
    ));
    let state = || {
        d.sql(
            &root,
            "SELECT DOLT_HASHOF('HEAD') AS head,
                DOLT_HASHOF_DB('WORKING') AS working, DOLT_HASHOF_DB('STAGED') AS staged,
                (SELECT COUNT(*) FROM operation_receipts) AS receipts,
                (SELECT COUNT(*) FROM artifacts) AS artifacts",
        )
    };
    let before = state();
    assert_eq!(before["rows"][0]["receipts"], 1);
    assert_eq!(before["rows"][0]["artifacts"], 1);
    let files = || {
        [
            fs::read(&first.path).unwrap(),
            fs::read(&second.path).unwrap(),
        ]
    };
    let original = files();
    with_running(&d, &root, |_| {
        let report = status(&d, cwd, AGENT);
        assert_eq!(first.item(&report)["state"], "blocked");
        assert_eq!(first.item(&report)["error"]["code"], "INVALID_RECORD");
        assert_eq!(second.item(&report)["state"], "add");
        let out = d.hive(
            cwd,
            &[
                "--agent", "draft", "apply", "--actor", ACTOR, "--item", &retry, "--item", &next,
            ],
            8,
        );
        assert_eq!(out["error"]["code"], "COMMIT_UNCERTAIN");
        let results = &out["context"]["items"];
        assert_eq!(results.as_array().unwrap().len(), 2);
        assert_eq!(results[0]["request_id"], first.request);
        assert_eq!(results[0]["outcome"], "uncertain");
        assert_eq!(results[0]["error"]["code"], "COMMIT_UNCERTAIN");
        assert_eq!(
            results[1],
            json!({"request_id":second.request,"outcome":"not_attempted"})
        );
    });
    assert_eq!(state(), before);
    assert_eq!(files(), original);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_issue_creation_checks_the_original_area_without_criteria() {
    check_creation_ancestry(AREA, false);
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn draft_issue_creation_checks_the_original_ancestor_with_criteria() {
    check_creation_ancestry(OTHER_AREA, true);
}

fn check_creation_ancestry(archive: &str, with_criteria: bool) {
    let d = Device::new("ancestry");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let state = d.fixture.0.join("state/hive/workspaces").join(&workspace);
    let marker = state.join("pending-request.json");
    d.sql(
        &root,
        &format!(
            "UPDATE areas SET parent_id = '{OTHER_AREA}' WHERE id = '{AREA}';
         CALL DOLT_COMMIT('-am','Set ancestry','--author','Synthetic <fixture@example.invalid>');"
        ),
    );
    // Two separately reviewed requests for identical content. Only the first
    // one is committed by Hive before an Area in its ancestry is archived.
    let (valid, original, invalid) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let prepare = || {
            let file = File::new_lite_task(&d, cwd, "Compare totals");
            if with_criteria {
                file.edit(
                    |h| h["acceptance_criteria"] = json!("Totals match"),
                    "Synthetic",
                );
            }
            file
        };
        let first = prepare();
        let second = prepare();
        let review = status(&d, cwd, AGENT);
        let valid = first.decision(&d, &review, "task.create", "allow");
        let invalid = second.decision(&d, &review, "task.create", "allow");
        let original = apply(&d, cwd, AGENT, &[&valid], 0);
        assert_eq!(original[0]["outcome"], "confirmed");
        assert_eq!(original[0]["result"]["number"], 2);
        (valid, original[0].clone(), invalid)
    });
    d.sql(
        &root,
        &format!(
            "UPDATE areas SET archived_at = UTC_TIMESTAMP(6) WHERE id = '{archive}';
         CALL DOLT_COMMIT('-am','Archive Area','--author','Synthetic <fixture@example.invalid>');"
        ),
    );

    // Reproduce an otherwise matching introduction edge in the stopped
    // synthetic database. Only its recorded base violates the creation guard.
    let (id, decision) = invalid.split_once('=').unwrap();
    let approved: Value = serde_json::from_slice(&fs::read(decision).unwrap()).unwrap();
    let mut evidence = approved["evidence"].clone();
    evidence["operation"] = json!("issue.create");
    let fingerprint = text(&evidence["fingerprint"]);
    let result =
        json!({"version":1, "issue_id":ABSENT, "area_id":AREA, "number":3, "issue_revision":REV});
    d.sql(&root, &format!(
        "SET @stamp = UTC_TIMESTAMP(6);
         INSERT INTO issues (id, number, area_id, title, body, type, status, acceptance_criteria, revision, created_at, updated_at)
         SELECT '{ABSENT}', 3, area_id, title, body, type, status, acceptance_criteria, '{REV}', @stamp, @stamp
         FROM issues WHERE number = 2;
         INSERT INTO task_schemas SELECT '{ABSENT}', schema_json FROM task_schemas
            WHERE issue_id = (SELECT id FROM issues WHERE number = 2);
         UPDATE workspace_counters SET next_value = 4 WHERE name = 'issue_number';
         INSERT INTO operation_receipts (request_id, kind, actor_ref, fingerprint, authorization_ref, workflow_evidence_json, base_commit, result_json, created_at)
         VALUES ('{id}', 'issue.create', '{ACTOR}', '{fingerprint}', 'fixture-reviewed', '{evidence}', DOLT_HASHOF('HEAD'), '{result}', @stamp);
         CALL DOLT_COMMIT('-am','Invalid creation base','--author','Synthetic <fixture@example.invalid>');"
    ));
    let intent = lost_ack(&d, &root, id);
    let invoke = |args: &[&str]| {
        d.command(&d.binary, cwd)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
    };
    let (retry, pending) = with_running(&d, &root, |_| {
        let good = apply(&d, cwd, AGENT, &[&valid], 0);
        assert_eq!(good[0]["outcome"], "replayed");
        assert_eq!(good[0]["confirmed_commit"], original["confirmed_commit"]);
        let retry = invoke(&["draft", "apply", "--actor", ACTOR, "--item", &invalid]);
        assert!(!marker.exists());
        place_marker(&state, &intent);
        (retry, fs::read(&marker).unwrap())
    });
    let recovery = invoke(&[
        "workspace",
        "recover",
        "--workspace",
        path(&root),
        "--dolt-bin",
        path(&d.dolt),
    ]);
    assert_eq!(
        (retry.status.code(), recovery.status.code()),
        (Some(8), Some(8)),
        "retry {} recovery {}",
        String::from_utf8_lossy(&retry.stdout),
        String::from_utf8_lossy(&recovery.stdout)
    );
    let retry = response(retry, 8);
    assert_eq!(retry["error"]["code"], "COMMIT_UNCERTAIN");
    assert_eq!(retry["context"]["items"][0]["outcome"], "uncertain");
    assert_eq!(response(recovery, 8)["error"]["code"], "COMMIT_UNCERTAIN");
    assert_eq!(fs::read(&marker).unwrap(), pending);
}

#[path = "draft/named.rs"]
mod named;
#[path = "draft/receipts.rs"]
mod receipts;
#[path = "draft/task_creation.rs"]
mod task_creation;

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn routine_drafts_bind_caller_and_recover_lost_acknowledgment() {
    let d = Device::new("routine-drafts");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let (created, request) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let task = File::new_lite_task(&d, cwd, "Check totals");
        task.edit(
            |h| h["acceptance_criteria"] = json!("Totals agree"),
            "Compare values.",
        );
        let scope = format!("task:{ISSUE}");
        let report = File::open(
            &d,
            cwd,
            &[
                "new",
                "artifact",
                "--title",
                "Comparison",
                "--scope",
                &scope,
            ],
        );
        report.edit(|_| {}, "Preliminary");
        let items = [&task.request[..], &report.request[..]];
        assert_eq!(task.item(&status(&d, cwd, AGENT))["state"], "add");
        d.error(
            cwd,
            &["draft", "apply", "--actor", ACTOR, "--item", &task.request],
            2,
            "INVALID_ARGUMENT",
        );
        d.error(
            cwd,
            &[
                "--agent",
                "--agent-role",
                "queen",
                "draft",
                "apply",
                "--actor",
                ACTOR,
                "--item",
                &task.request,
            ],
            2,
            "INVALID_ARGUMENT",
        );
        assert_eq!(task.item(&status(&d, cwd, AGENT))["state"], "add");
        let applied = apply(&d, cwd, AGENT, &items, 0);
        assert_eq!(applied[0]["result"]["number"], 2);
        assert_eq!(applied[1]["outcome"], "confirmed");
        let id = text(&applied[1]["result"]["artifact_id"]);
        let edit = File::open(&d, cwd, &["edit", "artifact", id, "--scope", &scope]);
        edit.edit(|_| {}, "Verified totals");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&edit.request], 0)[0]["outcome"],
            "confirmed"
        );
        let read = d.hive(
            cwd,
            &["--agent", "artifact", "show", id, "--scope", &scope],
            0,
        );
        assert_eq!(read["data"]["artifact"]["body"], "Verified totals");
        let replay = apply(&d, cwd, AGENT, &[&task.request], 0);
        assert_eq!(replay[0]["outcome"], "replayed");
        assert_eq!(
            replay[0]["confirmed_commit"],
            applied[0]["confirmed_commit"]
        );
        d.error(
            cwd,
            &[
                "--agent",
                "draft",
                "apply",
                "--actor",
                "other",
                "--item",
                &task.request,
            ],
            7,
            "AUTHORITY_UNVERIFIED",
        );
        // The marker represents a lost response to the last commit. No
        // subsequent request can be published until it is reconciled.
        let final_task = File::new_lite_task(&d, cwd, "Write report");
        final_task.edit(|_| {}, "Document verified totals.");
        let final_result = apply(&d, cwd, AGENT, &[&final_task.request], 0);
        (final_result[0].clone(), final_task.request)
    });
    let state = d.fixture.0.join("state/hive/workspaces").join(&workspace);
    let intent = lost_ack(&d, &root, &request);
    with_running(&d, &root, |_| {
        place_marker(&state, &intent);
        let retry = apply(&d, cwd, AGENT, &[&request], 0);
        assert_eq!(retry[0]["outcome"], "replayed");
        assert_eq!(retry[0]["confirmed_commit"], created["confirmed_commit"]);
        assert!(!state.join("pending-request.json").exists());
    });
    assert_eq!(
        d.sql(&root, "SELECT COUNT(*) AS total FROM operation_receipts")["rows"][0]["total"],
        4
    );
}
