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
        "issue create --decision invalid",
        "project create --decision invalid",
        "artifact create --decision invalid --review-id id",
        "artifact update id --request-id one --request-id two",
        "area create --decision invalid --unknown=literal",
        "project create --decision invalid --unknown=literal",
        "issue create --preview --unknown=literal",
        "artifact create --preview extra",
        "artifact update id --preview --unknown=literal",
        "issue cancel i --actor a --request-id r --if-match i=v --reason reason --preview",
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
    for domain in ["area", "project", "issue", "artifact"] {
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
        let fixture = Fixture::initialize(&empty_seed_sql(CASE_INSENSITIVE));
        fs::create_dir(fixture.root.join("work")).unwrap();
        let state = fixture.root.join("state/hive/v2/workspaces").join(id(1));
        register_fixture(&fixture, &fixture.root.join("workspace"), &state);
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
        if !args.contains(&"--work-root") || args.starts_with(&["config", "setup"]) {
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
    trial.run(
        &[&["--agent", "--agent-role", "queen"][..], &write].concat(),
        6,
    );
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
            assert_eq!(receipt.0, binding["operation"]);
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
    format!("{id}={}", result["issue_revision"].as_str().unwrap())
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
    trial.run(
        &[
            "config",
            "setup",
            "--work-root",
            ".",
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
        "issue",
        "create",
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
    assert_eq!(
        preview["request"]["content"].get("body_sha256"),
        Some(&Value::Null)
    );
    let file = trial.fixture.root.join("work/input.md");
    fs::write(&file, "").unwrap();
    let empty = trial.preview(&[&configured[..], &["--file", "input.md"]].concat());
    assert_ne!(empty["review_id"], preview["review_id"]);
    let issue = trial.allow(&explicit, &preview, "operator", 0);
    let issue_id = issue["issue_id"].as_str().unwrap();

    let update_request = id(103);
    let initial = expected(issue_id, &issue);
    let update = [
        "issue",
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
        "issue",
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
        "add-issue",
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
        "issue",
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
            "issue",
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
        "issue",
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
        "issue",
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
        "issue",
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
        "issue",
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
