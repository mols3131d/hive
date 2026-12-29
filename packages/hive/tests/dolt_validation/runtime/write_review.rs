//! Exercise the operator path with a real CLI and synthetic inputs.
use super::*;
use serde_json::json;

#[path = "write_review/diagnostics.rs"]
mod diagnostics;

fn trial_binary() -> PathBuf {
    std::env::var_os("HIVE_RUNTIME_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into())
        .into()
}

#[test]
fn write_review_errors_preserve_output_flags_and_literal_values() {
    let root = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(trial_binary())
            .env_clear()
            .env("HOME", root.path())
            .current_dir(root.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        output
    };
    for input in [
        "area create --decision invalid",
        "task create --builtin hivetask-rpi-lite --decision invalid",
        "project create --decision invalid",
        "artifact create --decision invalid --review-id id",
        "artifact update id --request-id one --request-id two",
        "area create --decision invalid --unknown=literal",
        "project create --decision invalid --unknown=literal",
        "task create --builtin hivetask-rpi-lite --preview --unknown=literal",
        "artifact create --preview extra",
        "artifact update id --preview --unknown=literal",
        "task cancel i --actor a --request-id r --if-match i=v --reason reason --preview",
        "area create --name n --slug s --actor a --request-id r --preview --review-id stale",
        "area create --name n --slug s --actor a --request-id r --evidence-file file --review-id stale --issuer-ref issuer",
    ] {
        let args = input.split_whitespace().collect::<Vec<_>>();
        let early = run(&[&["--json"][..], &args].concat());
        for flags in [&["--json"][..], &["--format", "json"]] {
            let late = run(&[&args[..], flags].concat());
            assert_eq!(early.stdout, late.stdout, "{input}");
            assert!(early.stderr.is_empty() && late.stderr.is_empty(), "{input}");
        }
        let report: Value = serde_json::from_slice(&early.stdout).unwrap();
        assert_eq!(report["command"], args[..2].join(" "));
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }
    for domain in ["area", "project", "task", "artifact"] {
        for literal in ["--review-id=--json", "--unknown=--json", "-- --json"] {
            let input = format!("{domain} create --decision invalid {literal}");
            let output = run(&input.split_whitespace().collect::<Vec<_>>());
            assert!(
                output.stdout.is_empty() && !output.stderr.is_empty(),
                "{input}"
            );
        }
    }
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
}

struct Trial {
    fixture: Fixture,
    binary: PathBuf,
    state: PathBuf,
    port: String,
}

impl Trial {
    fn start() -> Self {
        let seed = empty_seed_sql(CASE_INSENSITIVE) + &task_schemas::migration_sql(4);
        let fixture = Fixture::initialize(&seed);
        fs::create_dir(fixture.root.join("work")).unwrap();
        let state = fixture.root.join("state/hive/workspaces").join(id(1));
        let workspace = fixture.root.join("workspace");
        register_fixture(&fixture, &workspace, &state);
        write_task_descriptor(&workspace, &"a".repeat(40));
        let port = TcpListener::bind((HOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
            .to_string();
        let trial = Self {
            fixture,
            binary: trial_binary(),
            state,
            port,
        };
        trial.run(
            &[
                "workspace",
                "start",
                "--dolt-bin",
                trial.fixture.dolt.to_str().unwrap(),
                "--port",
                &trial.port,
            ],
            0,
        );
        trial
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = &self.fixture.root;
        let mut command = Command::new(&self.binary);
        command.arg("--json");
        if !args.contains(&"--work-root") {
            command.arg("--workspace").arg(root.join("workspace"));
        }
        command
            .env_clear()
            .env("HOME", root.join("home"))
            .env("XDG_STATE_HOME", root.join("state"))
            .current_dir(root.join("work"))
            .args(args);
        command
    }

    fn run(&self, args: &[&str], exit: i32) -> Value {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(exit), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], exit == 0);
        assert!(!report.to_string().contains("private-source"));
        report
    }

    fn preview(&self, args: &[&str]) -> Value {
        let report = self.run(&[args, &["--preview"]].concat(), 0);
        assert_eq!(report["data"]["outcome"], "preview");
        assert!(report["data"].get("decision").is_none());
        assert!(report["data"].get("evidence").is_none());
        report["data"].clone()
    }

    fn reader(&self) -> Conn {
        connect_owned(&self.state, &self.port, "reader")
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if self.state.join("server.json").exists() {
            self.run(&["workspace", "stop"], 0);
        }
    }
}

fn provenance<'a>(
    from: &'a str,
    until: &'a str,
    issuer: &'a str,
    evidence: &'a str,
) -> [&'a str; 14] {
    [
        "--authorization",
        "one-op",
        "--issuer-ref",
        issuer,
        "--source-ref",
        "private-source",
        "--evidence-id",
        evidence,
        "--evidence-revision",
        "r1",
        "--valid-from",
        from,
        "--expires-at",
        until,
    ]
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn installed_write_review_binds_one_request_and_leaves_recovery_to_writes() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let before = storage_state(&mut reader);
    let request = id(50);
    let args = [
        "area",
        "create",
        "--slug",
        "trial",
        "--name",
        "Synthetic Área",
        "--actor",
        "planner",
        "--request-id",
        &request,
    ];
    let workspace = id(1);
    let endpoint = [
        "--workspace-id",
        &workspace,
        "--database",
        "db",
        "--port",
        &trial.port,
    ];
    let explicit = [&args[..], &endpoint].concat();
    let area = trial.preview(&explicit);
    let binding = &area["request"]["binding"];
    assert_eq!(binding["workspace_id"], workspace);
    assert_eq!(binding["request_id"], request);
    assert_eq!(binding["operation"], "area.create");
    assert_eq!(binding["actor_ref"], "planner");
    assert_eq!(binding.get("parent_id"), Some(&Value::Null));
    assert_eq!(binding.get("expected_parent_revision"), Some(&Value::Null));
    assert_eq!(area["request"]["content"]["slug"], "trial");
    assert_eq!(trial.preview(&args), area);
    let review_id = area["review_id"].as_str().unwrap();
    let now = fixture_now();
    let start = fixture_timestamp(now - time::Duration::hours(1));
    let end = fixture_timestamp(now + time::Duration::hours(1));
    let refs = provenance(&start, &end, "operator", "decision");
    let decision = ["--decision", "allow", "--review-id", review_id];
    let allow = [&decision[..], &refs].concat();
    let other = id(51);
    for (index, change) in [(9, other.as_str()), (7, "other"), (5, "changed")] {
        let mut changed = args;
        changed[index] = change;
        if index == 9 {
            let preview = trial.preview(&changed);
            assert_ne!(preview["review_id"], review_id);
            assert_eq!(
                preview["request"]["binding"]["fingerprint"],
                binding["fingerprint"]
            );
        }
        let result = trial.run(&[&changed[..], &allow].concat(), 7);
        assert_eq!(result["error"]["code"], "AUTHORITY_UNVERIFIED");
    }
    for outcome in ["deny", "withdrawn"] {
        trial.run(
            &[
                &args[..],
                &["--decision", outcome, "--review-id", review_id],
            ]
            .concat(),
            7,
        );
    }
    let expired = fixture_timestamp(now - time::Duration::minutes(10));
    trial.run(
        &[
            &args[..],
            &decision,
            &provenance(&start, &expired, "operator", "decision"),
        ]
        .concat(),
        7,
    );
    trial.run(&[&args[..], &decision].concat(), 2);
    trial.run(
        &[&args[..], &["--preview", "--evidence-file", "unused"]].concat(),
        2,
    );
    trial.run(
        &[&args[..], &["--preview", "--workspace-id", &other]].concat(),
        7,
    );
    assert_eq!(before, storage_state(&mut reader));
    let marker = trial.state.join("pending-request.json");
    assert!(!marker.exists());
    let written = trial.run(&[&explicit[..], &allow].concat(), 0);
    assert_eq!(written["data"]["outcome"], "confirmed");
    let receipt = stored_receipt(&mut reader, &request);
    assert_eq!(receipt.2, binding["fingerprint"]);
    let evidence: Value = serde_json::from_str(&receipt.6).unwrap();
    assert_eq!(evidence["source_ref"], "private-source");
    assert_eq!(evidence.get("parent_id"), Some(&Value::Null));
    assert_eq!(evidence.get("expected_parent_revision"), Some(&Value::Null));

    // Simulate a crash between durable commit and marker removal.
    let committed = storage_state(&mut reader);
    let mut prior = trial.reader();
    let session = prior
        .query_first::<u64, _>("SELECT CONNECTION_ID()")
        .unwrap()
        .unwrap();
    drop(prior);
    wait_for_session_exit(&mut reader, session);
    record_intent(
        &trial.state,
        &json!({
            "version": 4, "kind": "area.create", "workspace_id": workspace,
            "launch_nonce": launch_nonce(&trial.state), "session_id": session,
            "request_id": request, "base_commit": receipt.4, "fingerprint": receipt.2,
            "area_id": written["data"]["result"]["area_id"],
            "receipt_digest": format!("{:x}", Sha256::digest(json!(receipt).to_string())),
        }),
    );
    let intent = fs::read(&marker).unwrap();
    trial.run(&[&args[..], &["--preview"]].concat(), 7);
    assert_eq!(fs::read(&marker).unwrap(), intent);
    assert_eq!(storage_state(&mut reader), committed);
    let replay = trial.run(&[&args[..], &allow].concat(), 0);
    assert_eq!(replay["data"]["outcome"], "replayed");
    assert_eq!(replay["data"]["confirmed_commit"], committed.0);
    assert_eq!(replay["data"]["result"], written["data"]["result"]);
    assert!(!marker.exists());
    assert_eq!(storage_state(&mut reader), committed);

    let project = [
        "project",
        "create",
        "--name",
        "Trial",
        "--actor",
        "planner",
        "--request-id",
        &other,
    ];
    let preview = trial.preview(&project);
    assert_eq!(preview, trial.preview(&[&project[..], &endpoint].concat()));
    assert_eq!(
        preview["request"]["binding"].get("membership"),
        Some(&Value::Null)
    );
    assert!(
        preview["request"]["binding"]
            .get("slug_assignment")
            .is_none()
    );
    let project_id = preview["review_id"].as_str().unwrap();
    check_project_refusals(&trial, &project, &preview);
    let write = [
        &project[..],
        &["--decision", "allow", "--review-id", project_id],
        &refs,
    ]
    .concat();
    trial.run(&[&["--agent"][..], &write].concat(), 6);
    assert_eq!(storage_state(&mut reader), committed);
    assert_eq!(trial.run(&write, 0)["data"]["outcome"], "confirmed");
    assert_eq!(
        stored_receipt(&mut reader, &other).2,
        preview["request"]["binding"]["fingerprint"]
    );
    let counts: (u64, u64, u64, u64) = reader
        .query_first(
            "SELECT (SELECT COUNT(*) FROM areas), (SELECT COUNT(*) FROM projects),
         (SELECT COUNT(*) FROM project_issues), (SELECT COUNT(*) FROM operation_receipts)",
        )
        .unwrap()
        .unwrap();
    assert_eq!(counts, (1, 1, 0, 2));
}

fn check_project_refusals(trial: &Trial, args: &[&str], preview: &Value) {
    let mut reader = trial.reader();
    let before = storage_state(&mut reader);
    let review_id = preview["review_id"].as_str().unwrap();
    for (decision, exit, code) in [
        ("deny", 7, "AUTHORITY_UNVERIFIED"),
        ("withdrawn", 7, "AUTHORITY_UNVERIFIED"),
        ("allow", 2, "INVALID_ARGUMENT"), // Missing provenance.
    ] {
        let args = [args, &["--decision", decision, "--review-id", review_id]].concat();
        assert_eq!(trial.run(&args, exit)["error"]["code"], code);
        assert_eq!(storage_state(&mut reader), before);
        assert!(!trial.state.join("pending-request.json").exists());
    }
    let file = trial.fixture.root.join("invalid-proof.json");
    let mut forged = preview["request"]["binding"].clone();
    forged["version"] = json!(2);
    forged["role"] = json!("operator");
    fs::write(
        &file,
        json!({"decision":"allow","evidence":forged}).to_string(),
    )
    .unwrap();
    let supplied = [args, &["--evidence-file", file.to_str().unwrap()]].concat();
    assert_eq!(
        trial.run(&supplied, 7)["error"]["code"],
        "AUTHORITY_UNVERIFIED"
    );
    assert_eq!(storage_state(&mut reader), before);
    assert!(!trial.state.join("pending-request.json").exists());
}

fn observed_now() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let second = time::OffsetDateTime::from_unix_timestamp(now.as_secs() as i64).unwrap();
    format!(
        "{}.{:06}Z",
        &fixture_timestamp(second)[..19],
        now.subsec_micros()
    )
}

impl Trial {
    fn allow(&self, args: &[&str], preview: &Value, issuer: &str, exit: i32) -> Value {
        let now = fixture_now();
        let start = fixture_timestamp(now - time::Duration::minutes(5));
        let end = fixture_timestamp(now + time::Duration::minutes(5));
        let binding = &preview["request"]["binding"];
        let request = binding["request_id"].as_str().unwrap();
        let refs = provenance(&start, &end, issuer, request);
        let decision = [
            "--decision",
            "allow",
            "--review-id",
            preview["review_id"].as_str().unwrap(),
        ];
        let mut reader = self.reader();
        let before = storage_state(&mut reader);
        let report = self.run(&[args, &decision, &refs].concat(), exit);
        if exit == 0 {
            assert_eq!(report["data"]["outcome"], "confirmed");
            let receipt = stored_receipt(&mut reader, request);
            let public = args[..2].join(".");
            assert_eq!(binding["operation"], public);
            assert_eq!(report["data"]["kind"], public);
            assert_eq!(report["data"]["request_id"], request);
            // The receipt retains the historical operation used by the fingerprint.
            let stored = match (args[0], args[1]) {
                ("task", action) => format!("issue.{action}"),
                ("project", "add-task") => "project.add-issue".to_owned(),
                _ => public,
            };
            assert_eq!(receipt.0, stored);
            assert_eq!(receipt.1, binding["actor_ref"]);
            assert_eq!(receipt.2, binding["fingerprint"]);
            assert_eq!(receipt.4, before.0);
            assert_eq!(
                storage_state(&mut reader).0,
                report["data"]["confirmed_commit"]
            );
            report["data"]["result"].clone()
        } else {
            assert_eq!(before, storage_state(&mut reader));
            assert!(!self.state.join("pending-request.json").exists());
            report["error"].clone()
        }
    }

    fn confirm(&self, args: &[&str]) -> Value {
        let preview = self.preview(args);
        self.allow(args, &preview, "operator", 0)
    }
}

fn expected(id: &str, result: &Value) -> String {
    format!("{id}={}", result["task_revision"].as_str().unwrap())
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn installed_write_review_follows_trial_from_backlog_through_independent_acceptance() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let area = trial.confirm(&[
        "area",
        "create",
        "--slug",
        "demo",
        "--name",
        "Demo",
        "--actor",
        "planner",
        "--request-id",
        &id(100),
    ]);
    let project = trial.confirm(&[
        "project",
        "create",
        "--name",
        "Demo",
        "--actor",
        "planner",
        "--request-id",
        &id(101),
    ]);
    let area_id = area["area_id"].as_str().unwrap();
    let project_id = project["project_id"].as_str().unwrap();
    let config = trial.fixture.root.join("home/.config/hive");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("scope-bindings.yml"),
        json!({"version": 1, "workspaces": [{
            "alias": "trial", "workspace_id": id(1), "root": trial.fixture.root.join("workspace"),
        }]})
        .to_string(),
    )
    .unwrap();
    trial.run(
        &[
            "config",
            "setup",
            "--work-root",
            ".",
            "--workspace-slug",
            "trial",
            "--area",
            area_id,
            "--project",
            project_id,
            "--workspace-id",
            &id(1),
            "--database",
            "db",
            "--port",
            &trial.port,
        ],
        0,
    );
    let create_request = id(102);
    let create = [
        "task",
        "create",
        "--builtin",
        "hivetask-rpi-lite",
        "--type",
        "task",
        "--title",
        "Task",
        "--actor",
        "planner",
        "--request-id",
        &create_request,
    ];
    let configured = [&create[..], &["--work-root", "."]].concat();
    let preview = trial.preview(&configured);
    let workspace_id = id(1);
    let explicit = [
        &create[..],
        &[
            "--area",
            area_id,
            "--workspace-id",
            &workspace_id,
            "--database",
            "db",
            "--port",
            &trial.port,
        ],
    ]
    .concat();
    assert_eq!(trial.preview(&explicit), preview);
    assert_eq!(preview["request"]["binding"]["operation"], "task.create");
    assert_eq!(preview["request"]["content"]["schema"], lite_schema());
    assert_eq!(
        preview["request"]["content"].get("body_sha256"),
        Some(&Value::Null)
    );
    let file = trial.fixture.root.join("work/input.md");
    fs::write(&file, "").unwrap();
    let empty = trial.preview(&[&configured[..], &["--file", "input.md"]].concat());
    assert_ne!(empty["review_id"], preview["review_id"]);
    let issue = trial.allow(&explicit, &preview, "operator", 0);
    let issue_id = issue["task_id"].as_str().unwrap();

    let update_request = id(103);
    let initial = expected(issue_id, &issue);
    let update = [
        "task",
        "update",
        issue_id,
        "--work-root",
        ".",
        "--actor",
        "planner",
        "--request-id",
        &update_request,
        "--acceptance-file",
        "input.md",
        "--if-match",
        &initial,
    ];
    let criteria = "Synthetic private criteria\r\n";
    fs::write(&file, criteria).unwrap();
    let preview = trial.preview(&update);
    assert!(!preview.to_string().contains("private criteria"));
    fs::write(&file, criteria.replace("\r\n", "\n")).unwrap();
    assert_eq!(
        trial.allow(&update, &preview, "operator", 7)["code"],
        "AUTHORITY_UNVERIFIED"
    );
    fs::write(&file, criteria).unwrap();
    let edited = trial.allow(&update, &preview, "operator", 0);
    let selected = trial.confirm(&[
        "task",
        "select",
        issue_id,
        "--area",
        area_id,
        "--actor",
        "planner",
        "--request-id",
        &id(104),
        "--if-match",
        &expected(issue_id, &edited),
    ]);
    let project_match = format!(
        "{project_id}={}",
        project["project_revision"].as_str().unwrap()
    );
    let link = id(105);
    let membership = [
        "project",
        "add-task",
        project_id,
        issue_id,
        "--area",
        area_id,
        "--actor",
        "planner",
        "--request-id",
        &link,
        "--if-match",
        &project_match,
        "--if-match",
    ];
    let stale = [&membership[..], &[initial.as_str()]].concat();
    assert_eq!(
        trial.allow(&stale, &trial.preview(&stale), "operator", 5)["code"],
        "STALE_REVISION"
    );
    let current = expected(issue_id, &selected);
    let valid = [&membership[..], &[current.as_str()]].concat();
    let preview = trial.preview(&valid);
    check_project_refusals(&trial, &valid, &preview);
    let mut changed = valid.clone();
    let other = id(199);
    changed[5] = &other;
    trial.allow(&changed, &preview, "operator", 7);
    let joined = trial.allow(&valid, &preview, "operator", 0);
    let brief = trial.publish_artifact(&area, 113, "planner", "Work brief", "Synthetic brief");
    let brief_id = brief["artifact_id"].as_str().unwrap();
    fs::write(&file, "Revised brief").unwrap();
    let update = trial.confirm(&[
        "artifact",
        "update",
        brief_id,
        "--area",
        area_id,
        "--if-match",
        &format!(
            "{brief_id}={}",
            brief["artifact_revision"].as_str().unwrap()
        ),
        "--actor",
        "planner",
        "--request-id",
        &id(114),
        "--file",
        "input.md",
    ]);
    assert_ne!(update["artifact_revision"], brief["artifact_revision"]);
    trial.read_artifact(brief_id, area_id, "Revised brief");

    let first = trial.confirm(&[
        "task",
        "claim",
        issue_id,
        "--work-root",
        ".",
        "--actor",
        "planner",
        "--request-id",
        &id(106),
        "--holder",
        "first",
        "--if-match",
        &expected(issue_id, &joined["membership"]),
    ]);
    let claim = first["claim_id"].as_str().unwrap();
    let mut current = expected(issue_id, &first);
    for (kind, number) in [("progress", 107), ("handoff", 108)] {
        fs::write(&file, format!("Private {kind} body")).unwrap();
        let note = trial.confirm(&[
            "task",
            "note",
            issue_id,
            "--kind",
            kind,
            "--file",
            "input.md",
            "--work-root",
            ".",
            "--actor",
            "first",
            "--claim",
            claim,
            "--request-id",
            &id(number),
            "--if-match",
            &current,
        ]);
        current = expected(issue_id, &note);
    }

    let release_request = id(109);
    let release = [
        "task",
        "release",
        issue_id,
        "--work-root",
        ".",
        "--actor",
        "first",
        "--holder",
        "first",
        "--claim",
        claim,
        "--stop-evidence",
        "stop-first",
        "--reason",
        "Hand over",
        "--request-id",
        &release_request,
        "--if-match",
        &current,
    ];
    let before = storage_state(&mut reader);
    trial.run(&[&release[..], &["--preview"]].concat(), 2);
    assert_eq!(storage_state(&mut reader), before);
    let observation = observed_now();
    let stopped = [
        &release[..],
        &["--stop-source-ref", "host", "--stopped-at", &observation],
    ]
    .concat();
    let preview = trial.preview(&stopped);
    assert_eq!(preview["request"]["binding"]["stop"]["claim_id"], claim);
    let mut changed = stopped.clone();
    changed[release.len() + 1] = "different-source";
    trial.allow(&changed, &preview, "operator", 7);
    let released = trial.allow(&stopped, &preview, "operator", 0);
    let second = trial.confirm(&[
        "task",
        "claim",
        issue_id,
        "--work-root",
        ".",
        "--actor",
        "planner",
        "--request-id",
        &id(110),
        "--holder",
        "second",
        "--if-match",
        &expected(issue_id, &released),
    ]);
    assert_ne!(second["claim_id"], claim);
    let result = trial.publish_artifact(&brief, 115, "second", "Report", "Private result body");
    let result_id = result["artifact_id"].as_str().unwrap();
    let submitted = trial.confirm(&[
        "task",
        "submit",
        issue_id,
        "--area",
        area_id,
        "--actor",
        "second",
        "--holder",
        "second",
        "--claim",
        second["claim_id"].as_str().unwrap(),
        "--stop-evidence",
        "stop-second",
        "--stop-source-ref",
        "host",
        "--stopped-at",
        &observed_now(),
        "--evidence",
        result_id,
        "--file",
        "input.md",
        "--request-id",
        &id(111),
        "--if-match",
        &expected(issue_id, &second),
    ]);
    fs::write(&file, "Independent outcome").unwrap();
    let current = expected(issue_id, &submitted);
    let accepted = id(112);
    let reviewed_at = observed_now();
    let accept = [
        "task",
        "accept",
        issue_id,
        "--work-root",
        ".",
        "--if-match",
        &current,
        "--submission",
        submitted["transition_id"].as_str().unwrap(),
        "--approval",
        "one-op",
        "--file",
        "input.md",
        "--request-id",
        &accepted,
    ];
    let self_review = [
        &accept[..],
        &[
            "--actor",
            "second",
            "--reviewer-ref",
            "second",
            "--reviewed-at",
            &reviewed_at,
        ],
    ]
    .concat();
    let denied = trial.allow(&self_review, &trial.preview(&self_review), "second", 7);
    assert_eq!(denied["code"], "AUTHORITY_UNVERIFIED");
    let independent = [
        &accept[..],
        &[
            "--actor",
            "reviewer",
            "--reviewer-ref",
            "reviewer",
            "--reviewed-at",
            &reviewed_at,
        ],
    ]
    .concat();
    let preview = trial.preview(&independent);
    trial.allow(&independent, &preview, "other", 7);
    trial.allow(&independent, &preview, "reviewer", 0);
    let result: (String, String, String, u64, u64, u64) = reader.query_first(
        "SELECT status, closed_by_ref, acceptance_criteria, (SELECT COUNT(*) FROM issue_claims),
        (SELECT COUNT(*) FROM issue_updates WHERE kind IN ('progress','handoff')),
        (SELECT COUNT(*) FROM operation_receipts) FROM issues"
    ).unwrap().unwrap();
    assert_eq!(
        result,
        ("done".into(), "reviewer".into(), criteria.into(), 0, 2, 16)
    );
}

impl Trial {
    fn publish_artifact(
        &self,
        area: &Value,
        number: u32,
        actor: &str,
        title: &str,
        body: &str,
    ) -> Value {
        let area_id = area["area_id"].as_str().unwrap();
        let expected = format!("{area_id}={}", area["area_revision"].as_str().unwrap());
        let path = self.fixture.root.join("work/input.md");
        fs::write(&path, body).unwrap();
        let request = id(number);
        let args = [
            "artifact",
            "create",
            "--work-root",
            ".",
            "--kind",
            "report",
            "--title",
            title,
            "--if-match",
            &expected,
            "--file",
            "input.md",
            "--actor",
            actor,
            "--request-id",
            &request,
        ];
        let preview = self.preview(&args);
        assert_eq!(preview["request"]["binding"]["area_id"], area_id);
        assert!(!preview.to_string().contains(body));
        self.run(
            &[
                &args[..],
                &["--preview", "--delegation-source", "unavailable"],
            ]
            .concat(),
            2,
        );
        self.run(
            &[
                &["--agent"][..],
                &args,
                &[
                    "--decision",
                    "allow",
                    "--review-id",
                    preview["review_id"].as_str().unwrap(),
                ],
            ]
            .concat(),
            6,
        );
        fs::write(&path, format!("{body} ")).unwrap();
        self.allow(&args, &preview, "operator", 7);
        fs::write(&path, body).unwrap();
        let result = self.allow(&args, &preview, "operator", 0);
        assert_ne!(result["area_revision"], area["area_revision"]);
        self.read_artifact(result["artifact_id"].as_str().unwrap(), area_id, body);
        result
    }

    fn read_artifact(&self, artifact: &str, area: &str, body: &str) {
        let result = self.run(
            &[
                "--agent",
                "artifact",
                "show",
                artifact,
                "--scope",
                &format!("area:{area}"),
            ],
            0,
        );
        assert_eq!(result["data"]["artifact"]["body"], body);
    }
}

const AGENT: &[&str] = &["--agent"];

impl Trial {
    // No host decisions, approval files or grants. Closed stdin also catches
    // any unexpected prompt that would prevent autonomous completion.
    fn routine(&self, actor: &str, number: u32, args: &[&str]) -> Value {
        let result = self.run(
            &[
                AGENT,
                args,
                &["--actor", actor, "--request-id", &id(number)],
            ]
            .concat(),
            0,
        );
        assert_eq!(result["data"]["outcome"], "confirmed");
        assert!(result["data"]["confirmed_commit"].is_string());
        result["data"]["result"].clone()
    }
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn routine_agent_plans_twenty_one_writes_without_decisions() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let write = |n, args: &[&str]| trial.routine("planner", n, args);
    let brief = "Compare synthetic totals and document discrepancies.";
    fs::write(trial.fixture.root.join("work/brief.md"), brief).unwrap();
    trial.run(&[AGENT, &["area", "list"]].concat(), 0);
    trial.run(&[AGENT, &["project", "list"]].concat(), 0);
    let area = write(
        100,
        &["area", "create", "--slug", "checks", "--name", "Checks"],
    );
    let project = write(101, &["project", "create", "--name", "Compare totals"]);
    let area_id = area["area_id"].as_str().unwrap();
    let project_id = project["project_id"].as_str().unwrap();
    let mut latest = area.clone();
    for (n, title) in ["Brief", "Plan", "Review checklist"]
        .into_iter()
        .enumerate()
    {
        latest = write(
            102 + n as u32,
            &[
                "artifact",
                "create",
                "--kind",
                "report",
                "--title",
                title,
                "--file",
                "brief.md",
                "--area",
                area_id,
                "--if-match",
                &format!("{area_id}={}", latest["area_revision"].as_str().unwrap()),
            ],
        );
        trial.read_artifact(latest["artifact_id"].as_str().unwrap(), area_id, brief);
    }
    let preview = trial.run(
        &[
            AGENT,
            &[
                "task",
                "create",
                "--builtin",
                "hivetask-rpi-lite",
                "--area",
                area_id,
                "--type",
                "task",
                "--title",
                "Compare partition 0",
                "--actor",
                "planner",
                "--request-id",
                &id(105),
                "--preview",
            ],
        ]
        .concat(),
        0,
    );
    assert_eq!(preview["data"]["outcome"], "preview");
    assert!(
        !preview["data"]["decision_required"]
            .as_str()
            .unwrap()
            .contains("--decision")
    );
    let mut membership = project.clone();
    for n in 0..9 {
        let issue = write(
            105 + 2 * n,
            &[
                "task",
                "create",
                "--builtin",
                "hivetask-rpi-lite",
                "--area",
                area_id,
                "--type",
                "task",
                "--title",
                &format!("Compare partition {n}"),
            ],
        );
        let issue_id = issue["task_id"].as_str().unwrap();
        let request = 106 + 2 * n;
        membership = write(
            request,
            &[
                "project",
                "add-task",
                project_id,
                issue_id,
                "--area",
                area_id,
                "--if-match",
                &format!(
                    "{project_id}={}",
                    membership["project_revision"].as_str().unwrap()
                ),
                "--if-match",
                &expected(issue_id, &issue),
            ],
        );
        let found = trial.run(
            &[
                AGENT,
                &[
                    "operation",
                    "show",
                    &id(request),
                    "--planning",
                    "project-add-task",
                    "--actor",
                    "planner",
                    "--area",
                    area_id,
                    "--task",
                    issue_id,
                    "--target-project",
                    project_id,
                ],
            ]
            .concat(),
            0,
        );
        assert_eq!(found["data"]["result"], membership);
    }
    let counts: (u64,u64,u64,u64) = reader.exec_first(
        "SELECT (SELECT COUNT(*) FROM artifact_areas WHERE area_id = ?),
         (SELECT COUNT(*) FROM issues WHERE area_id = ? AND status = 'backlog'),
         (SELECT COUNT(*) FROM project_issues WHERE project_id = ?),
         (SELECT COUNT(*) FROM operation_receipts WHERE actor_ref = 'planner' AND authorization_ref = 'routine:agent'
          AND kind IN ('issue.create','artifact.create','project.add-issue'))",
         (area_id,area_id,project_id)).unwrap().unwrap();
    assert_eq!(counts, (3, 9, 9, 21));
    let receipts: Vec<(String, String, String)> = reader
        .query(
            "SELECT request_id, kind, CAST(workflow_evidence_json AS CHAR)
         FROM operation_receipts WHERE actor_ref = 'planner'",
        )
        .unwrap();
    assert_eq!(receipts.len(), 23); // Includes the Area and Project setup.
    for (request, kind, evidence) in receipts {
        let proof: Value = serde_json::from_str(&evidence).unwrap();
        let routine = proof.get("routine").unwrap_or(&proof);
        assert_eq!(routine["version"], 3);
        assert_eq!(routine["caller"], "agent");
        assert_eq!(routine["actor_ref"], "planner");
        assert_eq!(routine["request_id"], request);
        assert_eq!(routine["operation"], kind);
        for key in ["role", "decision", "authorization_ref", "issuer_ref"] {
            assert!(routine.get(key).is_none(), "{key} in {kind}");
        }
    }
    trial.run(
        &[
            AGENT,
            &[
                "validate",
                "--all",
                "--workspace-id",
                &id(1),
                "--database",
                "db",
                "--port",
                &trial.port,
            ],
        ]
        .concat(),
        0,
    );
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn routine_coordination_handoff_and_independent_review() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let planner = |n, args: &[&str]| trial.routine("planner", n, args);
    let lead = |n, args: &[&str]| trial.routine("lead", n, args);
    let area = planner(
        200,
        &["area", "create", "--slug", "checks", "--name", "Checks"],
    );
    let area_id = area["area_id"].as_str().unwrap();
    let document = trial.fixture.root.join("work/input.md");
    fs::write(&document, "Both totals must match").unwrap();
    let task = |n, title: &str| {
        lead(
            n,
            &[
                "task",
                "create",
                "--builtin",
                "hivetask-rpi-lite",
                "--area",
                area_id,
                "--type",
                "task",
                "--title",
                title,
            ],
        )
    };
    let first = task(201, "Compare totals");
    let later = task(202, "Publish internal report");
    let issue = first["task_id"].as_str().unwrap();
    let dependent = later["task_id"].as_str().unwrap();
    let edit = |action: &str, revision: &str, extra: &[&str], actor: &str, n, exit| {
        let result = trial.run(
            &[
                AGENT,
                &[
                    "task",
                    action,
                    issue,
                    "--area",
                    area_id,
                    "--actor",
                    actor,
                    "--request-id",
                    &id(n),
                    "--if-match",
                    revision,
                ],
                extra,
            ]
            .concat(),
            exit,
        );
        if exit == 0 {
            assert_eq!(result["data"]["outcome"], "confirmed");
            result["data"]["result"].clone()
        } else {
            result["error"].clone()
        }
    };
    let links = lead(
        203,
        &[
            "task",
            "add-dependency",
            dependent,
            issue,
            "--area",
            area_id,
            "--prerequisite-area",
            area_id,
            "--if-match",
            &expected(dependent, &later),
            "--if-match",
            &expected(issue, &first),
        ],
    );
    let current = format!(
        "{issue}={}",
        links["prerequisite_revision"].as_str().unwrap()
    );
    let criteria = ["--acceptance-file", "input.md"];
    let before = storage_state(&mut reader);
    assert_eq!(
        edit(
            "update",
            &expected(issue, &first),
            &criteria,
            "lead",
            204,
            5
        )["code"],
        "STALE_REVISION"
    );
    assert_eq!(storage_state(&mut reader), before);
    let updated = edit("update", &current, &criteria, "lead", 205, 0);
    let selected = edit("select", &expected(issue, &updated), &[], "lead", 206, 0);
    let claim = edit(
        "claim",
        &expected(issue, &selected),
        &["--holder", "first"],
        "lead",
        207,
        0,
    );
    let before = storage_state(&mut reader);
    assert_eq!(
        edit(
            "claim",
            &expected(issue, &claim),
            &["--holder", "other"],
            "lead",
            208,
            5
        )["code"],
        "CLAIM_CONFLICT"
    );
    assert_eq!(storage_state(&mut reader), before);
    let holder = claim["claim_id"].as_str().unwrap();
    let next = "Left total verified. Compare the right total next.";
    fs::write(&document, next).unwrap();
    let note = edit(
        "note",
        &expected(issue, &claim),
        &[
            "--claim", holder, "--kind", "progress", "--file", "input.md",
        ],
        "first",
        209,
        0,
    );
    let handoff = lead(
        210,
        &[
            "artifact",
            "create",
            "--kind",
            "handoff",
            "--title",
            "Compare totals",
            "--area",
            area_id,
            "--if-match",
            &format!("{area_id}={}", area["area_revision"].as_str().unwrap()),
            "--file",
            "input.md",
        ],
    );
    edit(
        "release",
        &expected(issue, &note),
        &[
            "--holder",
            "first",
            "--claim",
            holder,
            "--reason",
            "Shift change",
            "--stop-evidence",
            "first-stop",
            "--stop-source-ref",
            "host",
            "--stopped-at",
            &observed_now(),
        ],
        "first",
        211,
        0,
    );
    // A replacement gets only the Area and Task. Discover the handoff and
    // current revision in fresh CLI processes after removing the scratch file.
    fs::remove_file(&document).unwrap();
    let scope = format!("area:{area_id}");
    let found = trial.run(
        &[AGENT, &["artifact", "list", "--scope", &scope]].concat(),
        0,
    );
    let report = &found["data"]["items"][0];
    assert_eq!(report["id"], handoff["artifact_id"]);
    let body = trial.run(
        &[
            AGENT,
            &[
                "artifact",
                "show",
                report["id"].as_str().unwrap(),
                "--scope",
                &scope,
            ],
        ]
        .concat(),
        0,
    );
    assert_eq!(body["data"]["artifact"]["body"], next);
    let shown = trial.run(&[AGENT, &["task", "show", issue]].concat(), 0);
    let fresh = format!(
        "{issue}={}",
        shown["data"]["task"]["revision"].as_str().unwrap()
    );
    let replacement = edit("claim", &fresh, &["--holder", "second"], "second", 212, 0);
    assert_ne!(replacement["claim_id"], holder);
    fs::write(&document, "Both totals match.").unwrap();
    let submitted = edit(
        "submit",
        &expected(issue, &replacement),
        &[
            "--holder",
            "second",
            "--claim",
            replacement["claim_id"].as_str().unwrap(),
            "--stop-evidence",
            "second-stop",
            "--stop-source-ref",
            "host",
            "--stopped-at",
            &observed_now(),
            "--evidence",
            "comparison",
            "--file",
            "input.md",
        ],
        "second",
        213,
        0,
    );
    fs::write(&document, "Compared independently. Totals agree.").unwrap();
    let accept = |actor, rev: &str, n, exit| {
        edit(
            "accept",
            rev,
            &[
                "--submission",
                submitted["transition_id"].as_str().unwrap(),
                "--approval",
                "comparison-check",
                "--reviewer-ref",
                actor,
                "--reviewed-at",
                &observed_now(),
                "--file",
                "input.md",
            ],
            actor,
            n,
            exit,
        )
    };
    let before = storage_state(&mut reader);
    let revision = expected(issue, &submitted);
    assert_eq!(
        accept("second", &revision, 214, 7)["code"],
        "AUTHORITY_UNVERIFIED"
    );
    assert_eq!(
        accept("planner", &expected(issue, &replacement), 215, 5)["code"],
        "STALE_REVISION"
    );
    assert_eq!(storage_state(&mut reader), before);
    assert_eq!(accept("planner", &revision, 216, 0)["status"], "done");
    let counts: (u64, u64) = reader
        .query_first(
            "SELECT (SELECT COUNT(*) FROM issue_claims), (SELECT COUNT(*) FROM operation_receipts)",
        )
        .unwrap()
        .unwrap();
    assert_eq!(counts, (0, 13));
}

#[test]
#[ignore = "requires pinned Dolt, local TCP and Linux pidfds"]
fn routine_relationship_removals_can_be_reversed() {
    let trial = Trial::start();
    let mut reader = trial.reader();
    let area = |n, slug| {
        trial.routine(
            "planner",
            n,
            &["area", "create", "--name", slug, "--slug", slug],
        )
    };
    let home = area(300, "home");
    let other = area(301, "other");
    let own = home["area_id"].as_str().unwrap();
    let outside = other["area_id"].as_str().unwrap();
    let create = |n, area, kind| {
        trial.routine(
            "lead",
            n,
            &[
                "task",
                "create",
                "--builtin",
                "hivetask-rpi-lite",
                "--area",
                area,
                "--type",
                kind,
                "--title",
                "Scope",
            ],
        )
    };
    let child = create(302, own, "task");
    let dependency = create(303, own, "task");
    let parent = create(304, own, "epic");
    let remote = create(305, outside, "task");
    let task = child["task_id"].as_str().unwrap();
    let required = dependency["task_id"].as_str().unwrap();
    let group = parent["task_id"].as_str().unwrap();
    let external = remote["task_id"].as_str().unwrap();
    let before = storage_state(&mut reader);
    let refused = trial.run(
        &[
            AGENT,
            &[
                "task",
                "add-dependency",
                task,
                external,
                "--area",
                own,
                "--prerequisite-area",
                outside,
                "--actor",
                "lead",
                "--request-id",
                &id(306),
                "--if-match",
                &expected(task, &child),
                "--if-match",
                &expected(external, &remote),
            ],
        ]
        .concat(),
        7,
    );
    assert_eq!(refused["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert_eq!(before, storage_state(&mut reader));

    let show =
        |issue: &str| trial.run(&[AGENT, &["task", "show", issue]].concat(), 0)["data"].clone();
    let revision = |issue: &str| {
        format!(
            "{issue}={}",
            show(issue)["task"]["revision"].as_str().unwrap()
        )
    };
    let change = |n, action, endpoint, options: &[&str]| {
        trial.routine(
            "lead",
            n,
            &[
                &[
                    "task",
                    action,
                    task,
                    "--area",
                    own,
                    "--if-match",
                    &revision(task),
                    "--if-match",
                    &revision(endpoint),
                ][..],
                options,
            ]
            .concat(),
        );
        show(task)
    };
    for n in 307..310 {
        let remove = n == 308;
        let action = if remove {
            "remove-dependency"
        } else {
            "add-dependency"
        };
        let data = change(n, action, required, &[required, "--prerequisite-area", own]);
        assert_eq!(
            data["prerequisites"]["items"],
            if remove { json!([]) } else { json!([required]) }
        );
    }
    for n in 310..313 {
        let clear = n == 311;
        let options = if clear {
            &["--old-parent", group, "--old-parent-area", own, "--clear"][..]
        } else {
            &["--parent", group, "--parent-area", own][..]
        };
        let data = change(n, "set-parent", group, options);
        assert_eq!(
            data["task"]["parent_id"],
            if clear { Value::Null } else { json!(group) }
        );
    }
}
