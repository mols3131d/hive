//! Each Hive call starts a fresh process with Device's empty environment and
//! isolated XDG roots. No request, note or Claim ID is part of the setup.
use super::*;
use project_slug::{init, with_running};

const COORDINATOR: &str = "fixture-coordinator";
const ORIGINAL: &str = "fixture-first-execution";
const REPLACEMENT: &str = "fixture-second-execution";
const NEXT: &str = "Next action: compare the two synthetic totals.";

fn uuid() -> String {
    fs::read_to_string("/proc/sys/kernel/random/uuid")
        .unwrap()
        .trim()
        .to_owned()
}

fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn section<'a>(result: &'a Value, name: &str) -> &'a Value {
    &result["data"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["section"] == name)
        .unwrap()["content"]
}

#[derive(Clone)]
struct Session<'a> {
    device: &'a Device,
    workspace: String,
    policy: &'a Path,
    assets: String,
    issue: String,
    area: String,
}

impl<'a> Session<'a> {
    // Only trusted installation inputs, the configured work root and Issue
    // number. Never read fixture SQL, another process's files or saved IDs.
    fn open(device: &'a Device, policy: &'a Path, selector: &str) -> Self {
        let config = device.hive(
            &device.repo,
            &["config", "show", "--scope", "work-root", "--verify-runtime"],
            0,
        );
        let config = &config["data"];
        let git = |root: &Path, args: &[&str]| {
            String::from_utf8(checked(device.command(&device.git, root).args(args)))
                .unwrap()
                .trim()
                .to_owned()
        };
        assert_eq!(
            git(policy, &["rev-parse", "HEAD"]),
            config["policy_revision"]
        );
        let assets = Path::new(text(&config["workspace_root"])).join("assets");
        assert_eq!(git(&assets, &["status", "--porcelain"]), "");
        let shown = device.hive(&device.repo, &["task", "show", selector], 0);
        assert_eq!(shown["context"]["db_commit"], config["dolt_commit"]);
        assert_eq!(shown["context"]["workspace_id"], config["workspace_id"]);
        let issue = &shown["data"]["task"];
        Self {
            device,
            workspace: text(&config["workspace_id"]).to_owned(),
            policy,
            assets: git(&assets, &["rev-parse", "HEAD"]),
            issue: text(&issue["id"]).to_owned(),
            area: text(&issue["area_id"]).to_owned(),
        }
    }

    fn run(&self, args: &[&str], exit: i32) -> Value {
        self.device.hive(&self.device.repo, args, exit)
    }

    fn show(&self) -> Value {
        self.run(&["task", "show", &self.issue], 0)
    }

    fn context(&self, actor: &str, extra: &[&str], exit: i32) -> Value {
        self.run(
            &[
                &[
                    "context",
                    "resolve",
                    "--actor",
                    actor,
                    "--policy-root",
                    path(self.policy),
                    "--asset-commit",
                    &self.assets,
                    "--task",
                    &self.issue,
                ][..],
                extra,
            ]
            .concat(),
            exit,
        )
    }

    fn discover(&self) -> Value {
        let found = self.context(
            COORDINATOR,
            &["--work-root", path(&self.device.repo), "--list-handoffs"],
            0,
        );
        assert_eq!(found["context"]["workspace_id"], self.workspace);
        assert_eq!(
            found["context"]["scope"],
            json!({"task_id": self.issue, "area_id": self.area, "project_id": null})
        );
        assert_eq!(found["context"]["asset_commit"], self.assets);
        assert!(!found.to_string().contains(NEXT));
        assert!(!found.to_string().contains(ORIGINAL));
        assert!(!found.to_string().contains(REPLACEMENT));
        assert!(found["data"].get("sections").is_none());
        found
    }

    fn evidence(&self, actor: &str) -> Value {
        json!({
            "version": 1, "workspace_id": self.workspace, "actor_ref": actor,
            "area_id": self.area, "task_id": self.issue, "evidence_id": uuid(),
            "revision": "r1", "source_ref": "fixture-source", "issuer_ref": "fixture-operator",
            "valid_from": "2020-01-01T00:00:00Z", "expires_at": "2099-01-01T00:00:00Z", "withdrawn": false,
        })
    }

    fn with_evidence(&self, value: Value, call: impl FnOnce(&str) -> Value) -> Value {
        let file = self.device.fixture.0.join("decision.json");
        fs::write(&file, value.to_string()).unwrap();
        let result = call(path(&file));
        fs::remove_file(file).unwrap();
        result
    }

    fn write(&self, action: &str, args: &[&str], mut e: Value, payload: Value, exit: i32) -> Value {
        let request = uuid();
        e["operation"] = json!(format!("task.{action}"));
        e["authorization_ref"] = json!("fixture-decision");
        e["fingerprint"] = json!(digest(&payload.to_string()));
        e["request_id"] = json!(request);
        let expected = format!("{}={}", self.issue, text(&e["expected_task_revision"]));
        self.with_evidence(json!({"decision":"allow", "evidence":e}), |file| {
            self.run(
                &[
                    &[
                        "--agent",
                        "task",
                        action,
                        &self.issue,
                        "--area",
                        &self.area,
                        "--actor",
                        text(&e["actor_ref"]),
                        "--if-match",
                        &expected,
                        "--request-id",
                        &request,
                        "--evidence-file",
                        file,
                    ][..],
                    args,
                ]
                .concat(),
                exit,
            )
        })
    }

    fn claim(&self, revision: &str, holder: &str, exit: i32) -> Value {
        let mut e = self.evidence(COORDINATOR);
        e["holder_ref"] = json!(holder);
        e["expected_task_revision"] = json!(revision);
        self.write(
            "claim",
            &["--holder", holder],
            e,
            json!([
                1,
                "issue.claim",
                self.workspace,
                self.area,
                self.issue,
                COORDINATOR,
                revision,
                holder
            ]),
            exit,
        )
    }

    fn note(
        &self,
        actor: &str,
        claim: &str,
        rev: &str,
        kind: &str,
        body: &str,
        exit: i32,
    ) -> Value {
        let file = self.device.fixture.0.join("note.md");
        fs::write(&file, body).unwrap();
        let mut e = self.evidence(actor);
        e["claim_id"] = json!(claim);
        e["expected_task_revision"] = json!(rev);
        let result = self.write(
            "note",
            &["--claim", claim, "--kind", kind, "--file", path(&file)],
            e,
            json!([
                1,
                "issue.note",
                self.workspace,
                self.area,
                self.issue,
                actor,
                claim,
                rev,
                kind,
                digest(body)
            ]),
            exit,
        );
        fs::remove_file(file).unwrap();
        result
    }

    fn release(&self, claim: &str, rev: &str, verified: bool) -> Value {
        let mut e = self.evidence(ORIGINAL);
        let reason = "Synthetic work stopped";
        let now = time::OffsetDateTime::from_unix_timestamp_nanos(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos() as i128,
        )
        .unwrap();
        let observed = format!(
            "{}T{:02}:{:02}:{:02}.{:06}Z",
            now.date(),
            now.hour(),
            now.minute(),
            now.second(),
            now.microsecond()
        );
        let stop = json!({
            "version": 1, "kind": if verified {"execution_stopped"} else {"session_ended"},
            "evidence_ref": "fixture-stop", "workspace_id": self.workspace, "task_id": self.issue,
            "claim_id": claim, "holder_ref": ORIGINAL, "source_ref": "fixture-host-observation",
            "observed_at": observed,
        });
        e["holder_ref"] = json!(ORIGINAL);
        e["expected_task_revision"] = json!(rev);
        e["stop"] = stop.clone();
        // The proof hashes the persisted field name, even for public Task evidence.
        let mut stored_stop = stop;
        stored_stop.as_object_mut().unwrap().remove("task_id");
        stored_stop["issue_id"] = json!(self.issue);
        self.write(
            "release",
            &[
                "--holder",
                ORIGINAL,
                "--claim",
                claim,
                "--stop-evidence",
                "fixture-stop",
                "--reason",
                reason,
            ],
            e,
            json!([
                1,
                "issue.release",
                self.workspace,
                self.area,
                self.issue,
                ORIGINAL,
                rev,
                stored_stop,
                digest(reason),
                null
            ]),
            if verified { 0 } else { 7 },
        )
    }

    fn declaration(&self, found: &Value, record: &Value, op: &str) -> Value {
        let mut e = self.evidence(COORDINATOR);
        e["invocation_id"] = json!(uuid());
        e["db_commit"] = found["context"]["db_commit"].clone();
        e["operations"] = json!([op]);
        e["record"] = record.clone();
        e
    }

    fn disclose(&self, e: &Value, exit: i32) -> Value {
        self.with_evidence(json!({"version":1,"handoff":e}), |file| {
            self.context(
                COORDINATOR,
                &[
                    "--work-root",
                    path(&self.device.repo),
                    "--invocation-id",
                    text(&e["invocation_id"]),
                    "--evidence-file",
                    file,
                ],
                exit,
            )
        })
    }

    fn current_claim(&self, found: &Value) -> Value {
        let request = text(&found["data"]["claim_request_id"]);
        let record = json!({"kind":"operation_receipt","id":request,"revision":found["context"]["db_commit"]});
        let e = self.declaration(found, &record, "inspect_operation_receipt");
        let report = self.with_evidence(e.clone(), |file| {
            self.run(
                &[
                    "operation",
                    "show",
                    request,
                    "--task",
                    &self.issue,
                    "--area",
                    &self.area,
                    "--actor",
                    COORDINATOR,
                    "--work-root",
                    path(&self.device.repo),
                    "--invocation-id",
                    text(&e["invocation_id"]),
                    "--evidence-file",
                    file,
                ],
                0,
            )
        });
        assert_eq!(
            report["context"]["db_commit"],
            found["context"]["db_commit"]
        );
        assert_eq!(report["data"]["kind"], "task.claim");
        let current = &report["data"]["current_claim"];
        assert_eq!(current["claim_id"], report["data"]["result"]["claim_id"]);
        assert_eq!(
            current["holder_ref"],
            report["data"]["result"]["holder_ref"]
        );
        current.clone()
    }
}

fn record(session: Session<'_>) -> String {
    let shown = session.show();
    let claimed = session.claim(text(&shown["data"]["task"]["revision"]), ORIGINAL, 0);
    let claim = text(&claimed["data"]["result"]["claim_id"]);
    let mut revision = claimed["data"]["result"]["task_revision"].clone();
    for (kind, body) in [
        ("progress", "Collected both totals"),
        ("evidence", "Checked the fixture row count"),
        ("handoff", NEXT),
    ]
    .into_iter()
    .chain(std::iter::repeat_n(("progress", "Unrelated update"), 26))
    {
        let note = session.note(ORIGINAL, claim, text(&revision), kind, body, 0);
        revision = note["data"]["result"]["task_revision"].clone();
    }
    claim.to_owned()
}

fn verify_then_release(session: Session<'_>) {
    let shown = session.show();
    let revision = text(&shown["data"]["task"]["revision"]);
    let unavailable = session.context("fixture-other", &["--list-handoffs"], 0);
    assert_eq!(unavailable["data"]["claimed"], true);
    assert!(unavailable["data"]["claim_request_id"].is_null());
    let found = session.discover();
    assert_eq!(found["context"]["db_commit"], shown["context"]["db_commit"]);
    assert_eq!(found["data"]["claimed"], true);
    let request = text(&found["data"]["claim_request_id"]);
    assert!(!unavailable.to_string().contains(request));
    let denied = session.run(
        &[
            "operation",
            "show",
            request,
            "--area",
            &session.area,
            "--task",
            &session.issue,
            "--actor",
            COORDINATOR,
            "--invocation-id",
            &uuid(),
        ],
        7,
    );
    assert_eq!(denied["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert!(!denied.to_string().contains(ORIGINAL));
    let current = session.current_claim(&found);
    assert_eq!(current["holder_ref"], ORIGINAL);
    assert_eq!(current["claim_id"], shown["data"]["claim_id"]);
    let id = text(&current["claim_id"]);
    assert_eq!(
        session.release(id, revision, false)["error"]["code"],
        "AUTHORITY_UNVERIFIED"
    );
    assert_eq!(
        session.claim(revision, REPLACEMENT, 5)["error"]["code"],
        "CLAIM_CONFLICT"
    );
    assert_eq!(shown, session.show());
    let released = session.release(id, revision, true);
    assert_eq!(released["data"]["outcome"], "confirmed");
    assert_eq!(released["data"]["result"]["former_claim_id"], id);
    assert_eq!(released["data"]["result"]["former_holder_ref"], ORIGINAL);
    let after = session.show();
    assert_eq!(
        after["context"]["db_commit"],
        released["data"]["confirmed_commit"]
    );
    assert_eq!(after["data"]["task"]["status"], "todo");
    assert!(after["data"].get("claim_id").is_none());
}

fn resume(session: Session<'_>) -> Value {
    let shown = session.show();
    let found = session.discover();
    let commit = &found["context"]["db_commit"];
    assert_eq!(commit, &shown["context"]["db_commit"]);
    assert_eq!(found["data"]["claimed"], false);
    assert!(found["data"]["claim_request_id"].is_null());
    let note = &found["data"]["note"];
    assert_eq!(note["revision"], *commit);
    assert_eq!(note["kind"], "task_update");
    assert_eq!(found["data"]["ambiguous"], false);
    assert_eq!(shown["data"]["updates"]["truncated"], true);
    let updates = shown["data"]["updates"]["items"].as_array().unwrap();
    assert_eq!(updates.len(), 25);
    assert!(!updates.contains(&note["id"]));

    let missing = session.context(COORDINATOR, &[], 7);
    assert_eq!(missing["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert!(!missing.to_string().contains(NEXT));
    for (key, value, exit, code) in [
        ("withdrawn", json!(true), 7, "AUTHORITY_UNVERIFIED"),
        (
            "expires_at",
            json!("2021-01-01T00:00:00Z"),
            7,
            "AUTHORITY_UNVERIFIED",
        ),
        ("actor_ref", json!("fixture-other"), 6, "UNAUTHORIZED"),
        ("task_id", json!(ABSENT), 6, "UNAUTHORIZED"),
    ] {
        let mut denied = session.declaration(&found, note, "read_handoff_body");
        denied[key] = value;
        let refusal = session.disclose(&denied, exit);
        assert_eq!(refusal["error"]["code"], code);
        assert!(!refusal.to_string().contains(NEXT));
    }
    let read = |found: &Value| {
        let declaration = session.declaration(found, &found["data"]["note"], "read_handoff_body");
        let result = session.disclose(&declaration, 0);
        assert_eq!(
            result["context"]["db_commit"],
            found["context"]["db_commit"]
        );
        let handoff = section(&result, "handoff");
        assert_eq!(handoff["source_kind"], "task_update");
        assert_eq!(handoff["id"], note["id"]);
        assert_eq!(handoff["body"], NEXT);
        assert_eq!(handoff["revision"], found["context"]["db_commit"]);
        section(&result, "task").clone()
    };
    let before = read(&found);
    assert_eq!(before["claimed"], false);
    assert_eq!(
        before["record"]["revision"],
        shown["data"]["task"]["revision"]
    );
    let claim = session.claim(text(&before["record"]["revision"]), REPLACEMENT, 0);
    let result = &claim["data"]["result"];
    let stale = session.declaration(&found, note, "read_handoff_body");
    let refused = session.disclose(&stale, 6);
    assert_eq!(refused["error"]["code"], "UNAUTHORIZED");
    assert!(!refused.to_string().contains(NEXT));

    let latest = session.show();
    let refreshed = session.discover();
    assert_eq!(
        refreshed["context"]["db_commit"],
        latest["context"]["db_commit"]
    );
    assert_eq!(
        latest["context"]["db_commit"],
        claim["data"]["confirmed_commit"]
    );
    assert_eq!(latest["data"]["claim_id"], result["claim_id"]);
    assert_eq!(latest["data"]["task"]["revision"], result["task_revision"]);
    let after = read(&refreshed);
    assert_eq!(after["claimed"], true);
    assert_eq!(after["record"]["revision"], result["task_revision"]);
    assert_eq!(
        session.current_claim(&refreshed),
        json!({"claim_id":result["claim_id"],"holder_ref":REPLACEMENT})
    );
    latest
}

pub(super) fn fixture(extra: &str, exercise: impl FnOnce(&Device, &Path, &Path, &str)) {
    let device = Device::new("work");
    let root = device.fixture.dir("workspace");
    let workspace = init(&device, &root);
    let policy = std::env::var_os("HIVE_TEST_POLICY_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // Fetch just the descriptor pin from this checkout, without a remote.
            let descriptor = fs::read_to_string(root.join("hive-workspace.yml")).unwrap();
            let pin = descriptor
                .lines()
                .find_map(|l| l.strip_prefix("policy_revision: "))
                .unwrap();
            let policy = device.fixture.dir("policy");
            for args in [
                &["init", "-q"][..],
                &[
                    "fetch",
                    "--no-tags",
                    "--depth=1",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/../.."),
                    pin,
                ],
                &["checkout", "-q", "--detach", pin],
            ] {
                checked(device.command(&device.git, &policy).args(args));
            }
            policy
        });
    let seed = WORKSPACE_SCOPE_SQL
        .replace("{area}", AREA)
        .replace("{project}", PROJECT)
        .replace("{revision}", REV);
    device.sql(&root, &seed);
    device.sql(&root, &format!(
        "INSERT INTO issues (id, number, area_id, title, type, status, acceptance_criteria, revision, created_at, updated_at)
         VALUES ('{ISSUE}', 1, '{AREA}', 'Synthetic issue', 'task', 'todo', 'Compare totals', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE workspace_counters SET next_value = 2 WHERE name = 'issue_number';
         {extra}
         CALL DOLT_COMMIT('-am', 'Seed Issue', '--author', 'Synthetic <fixture@example.invalid>');"
    ));
    with_running(&device, &root, |port| {
        device.hive(
            &device.repo,
            &[
                "config",
                "setup",
                "--workspace",
                path(&root),
                "--workspace-id",
                &workspace,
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
        exercise(&device, &root, &policy, port);
    });
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn record_handoff_from_work_root_and_issue() {
    fixture("", |device, _, policy, _| {
        let open = || Session::open(device, policy, "#1");
        // Only the test oracle retains the prior Claim ID, to attempt a stale write.
        let original_claim = record(open());
        verify_then_release(open());
        let latest = resume(open());
        assert_ne!(latest["data"]["claim_id"], original_claim);
        let session = open();
        let revision = text(&latest["data"]["task"]["revision"]);
        for id in [&original_claim[..], text(&latest["data"]["claim_id"])] {
            assert_eq!(
                session.note(ORIGINAL, id, revision, "progress", "Stale execution", 5)["error"]["code"],
                "CLAIM_MISMATCH"
            );
        }
        assert_eq!(latest, session.show());
        let progress = session.note(
            REPLACEMENT,
            text(&latest["data"]["claim_id"]),
            revision,
            "progress",
            "Synthetic totals compared",
            0,
        );
        assert_eq!(progress["data"]["outcome"], "confirmed");
    });
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn record_handoff_large_issue_keeps_discovery_separate_from_body_limits() {
    let extra = format!(
        "UPDATE issues SET title = 'Big issue', body = REPEAT('x', 65500),
         acceptance_criteria = 'Validate' WHERE id = '{ISSUE}';"
    );
    fixture(&extra, |device, _, policy, _| {
        let open = || Session::open(device, policy, "#1");
        let session = open();
        let shown = session.show();
        assert_eq!(text(&shown["data"]["task"]["body"]).len(), 65_500);
        let claim = session.claim(text(&shown["data"]["task"]["revision"]), ORIGINAL, 0);
        let result = &claim["data"]["result"];
        let note = session.note(
            ORIGINAL,
            text(&result["claim_id"]),
            text(&result["task_revision"]),
            "handoff",
            NEXT,
            0,
        );
        for active in [true, false] {
            let session = open();
            let shown = session.show();
            let found = session.context(COORDINATOR, &["--list-handoffs", "--budget", "65536"], 0);
            let data = &found["data"];
            assert_eq!(found["context"]["db_commit"], shown["context"]["db_commit"]);
            assert_eq!(
                data,
                &json!({
                    "note": {"kind":"task_update", "id":note["data"]["result"]["note_id"],
                             "revision":found["context"]["db_commit"]},
                    "artifacts":[], "ambiguous":false, "omitted":0, "next_cursor":null,
                    "claimed":active, "claim_request_id":data["claim_request_id"],
                })
            );
            assert_eq!(data["claim_request_id"].is_string(), active);
            assert_eq!(
                session.context(COORDINATOR, &["--list-handoffs", "--budget", "1"], 0)["data"],
                *data
            );
            let e = session.declaration(&found, &data["note"], "read_handoff_body");
            let disclosure = session.with_evidence(json!({"version":1,"handoff":e}), |file| {
                session.context(
                    COORDINATOR,
                    &[
                        "--budget",
                        "65536",
                        "--invocation-id",
                        text(&e["invocation_id"]),
                        "--evidence-file",
                        file,
                    ],
                    2,
                )
            });
            // The Issue fits in 64 KiB on its own, but the handoff does not fit with it.
            let full = session.context(COORDINATOR, &["--budget", "65500"], 2);
            for (failure, kind, id) in [
                (&full, "task", session.issue.as_str()),
                (&disclosure, "task_update", text(&data["note"]["id"])),
            ] {
                assert_eq!(failure["error"]["code"], "CONTEXT_LIMIT");
                assert_eq!(failure["error"]["details"], json!({"kind":kind,"id":id}));
            }
            for reply in [&found, &full, &disclosure] {
                for hidden in ["Big issue", "xxxxxxxx", "Validate", NEXT, ORIGINAL] {
                    assert!(!reply.to_string().contains(hidden));
                }
            }
            if active {
                let current = session.current_claim(&found);
                assert_eq!(current["holder_ref"], ORIGINAL);
                session.release(
                    text(&current["claim_id"]),
                    text(&shown["data"]["task"]["revision"]),
                    true,
                );
            } else {
                assert_eq!(shown["data"]["task"]["status"], "todo");
                assert!(shown["data"].get("claim_id").is_none());
                assert!(data["claim_request_id"].is_null());
            }
        }
    });
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn record_handoff_requires_explicit_selection_across_pages() {
    use std::fmt::Write;

    const MIXED: &str = "01900000-0000-7000-8000-000000000010";
    const NOTE: &str = "01900000-0000-7000-8000-000000000011";
    const ARTIFACT: &str = "01900000-0000-7000-8000-000000000012";
    let mut extra = format!(
        "INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at)
         VALUES ('{MIXED}', 2, '{AREA}', 'Another Issue', 'task', 'todo', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         UPDATE workspace_counters SET next_value = 3 WHERE name = 'issue_number';
         INSERT INTO issue_updates VALUES ('{NOTE}', '{MIXED}', 'handoff', 'Unselected note', 'fixture-author', UTC_TIMESTAMP(6), NULL);
         INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
         VALUES ('{ARTIFACT}', 'handoff', 'Other title', 'Other body', 'fixture-author', 'other-rev', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO artifact_issues VALUES ('{ARTIFACT}', '{MIXED}');"
    );
    for n in 1..=26 {
        let id = format!("01900000-0000-7000-8000-00000001{n:04}");
        writeln!(extra,
            "INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
             VALUES ('{id}', 'handoff', 'Hidden title {n}', 'Selected body {n}', 'fixture-author', 'rev-{n}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
             INSERT INTO artifact_issues VALUES ('{id}', '{ISSUE}');"
        ).unwrap();
    }
    fixture(&extra, |device, root, policy, port| {
        let mixed = Session::open(device, policy, "#2");
        let both = mixed.discover();
        assert_eq!(both["data"]["note"]["id"], NOTE);
        assert_eq!(both["data"]["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(both["data"]["artifacts"][0]["id"], ARTIFACT);
        assert_eq!(both["data"]["ambiguous"], true);
        assert_eq!(
            mixed.context(COORDINATOR, &[], 2)["error"]["code"],
            "AMBIGUOUS_SCOPE"
        );
        let session = Session::open(device, policy, "#1");
        let listed = session.discover();
        let query = [
            "--agent",
            "context",
            "resolve",
            "--task",
            "#1",
            "--policy-root",
            path(policy),
            "--asset-commit",
            &session.assets,
            "--actor",
            COORDINATOR,
            "--list-handoffs",
        ];
        let agent = session.run(&query, 0);
        assert_eq!(agent["data"], listed["data"]);
        for unrelated in [
            MIXED,
            NOTE,
            ARTIFACT,
            "other-rev",
            "Other title",
            "Other body",
        ] {
            assert!(!listed.to_string().contains(unrelated));
        }
        assert!(!listed.to_string().contains("Hidden title"));
        assert!(!listed.to_string().contains("Selected body"));
        assert!(!listed.to_string().contains("Unselected note"));
        assert!(listed["data"]["note"].is_null());
        assert_eq!(listed["data"]["ambiguous"], true);
        assert_eq!(listed["data"]["artifacts"].as_array().unwrap().len(), 25);
        assert_eq!(listed["data"]["omitted"], 1);
        let continuation = [
            "--list-handoffs",
            "--cursor",
            text(&listed["data"]["next_cursor"]),
        ];
        let last = session.context(COORDINATOR, &continuation, 0);
        assert_eq!(last["data"]["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(last["data"]["artifacts"][0]["revision"], "rev-26");
        assert_eq!(last["data"]["ambiguous"], true);
        assert!(last["data"]["next_cursor"].is_null());
        assert_eq!(
            session.context("another-actor", &continuation, 5)["error"]["code"],
            "STALE_CURSOR"
        );
        let changed_budget = [&continuation[..], &["--budget", "1"]].concat();
        assert_eq!(
            session.context(COORDINATOR, &changed_budget, 5)["error"]["code"],
            "STALE_CURSOR"
        );
        let refused = session.context(COORDINATOR, &[], 2);
        assert_eq!(refused["error"]["code"], "AMBIGUOUS_SCOPE");
        assert!(!refused.to_string().contains("Selected body"));

        let denied = session.run(&[query.as_slice(), &["--bot", ABSENT]].concat(), 6);
        assert_eq!(denied["error"]["code"], "UNAUTHORIZED");
        assert!(denied.get("data").is_none());
        let third = &listed["data"]["artifacts"][2];
        assert_eq!(third["revision"], "rev-3");
        let proof = || session.declaration(&listed, third, "disclose_artifact_body");
        for extra in [
            ["--list-handoffs", "--include-artifact", text(&third["id"])],
            ["--list-handoffs", "--invocation-id", &uuid()],
        ] {
            assert_eq!(
                session.context(COORDINATOR, &extra, 2)["error"]["code"],
                "INVALID_ARGUMENT"
            );
        }
        let mismatched = session.with_evidence(json!({"version":1,"handoff":proof()}), |file| {
            session.context(
                COORDINATOR,
                &["--invocation-id", &uuid(), "--evidence-file", file],
                6,
            )
        });
        assert_eq!(mismatched["error"]["code"], "UNAUTHORIZED");
        assert!(!mismatched.to_string().contains("Selected body"));
        let mut stale = proof();
        stale["record"]["revision"] = json!("rev-2");
        let denied = session.disclose(&stale, 6);
        assert_eq!(denied["error"]["code"], "UNAUTHORIZED");
        assert!(!denied.to_string().contains("Selected body"));
        let result = session.disclose(&proof(), 0);
        let chosen = section(&result, "handoff");
        assert_eq!(chosen["source_kind"], "artifact");
        assert_eq!(chosen["id"], third["id"]);
        assert_eq!(chosen["body"], "Selected body 3");
        assert!(!result.to_string().contains("Unselected note"));
        assert!(!result.to_string().contains("Selected body 2"));

        let explicit = session.context(
            COORDINATOR,
            &[
                "--list-handoffs",
                "--workspace",
                path(root),
                "--workspace-id",
                &session.workspace,
                "--database",
                "db",
                "--port",
                port,
            ],
            0,
        );
        assert_eq!(explicit["data"], listed["data"]);
        assert_eq!(
            explicit["context"]["db_commit"],
            listed["context"]["db_commit"]
        );
        for (location, exit, code) in [
            (&device.repo, 4, "INCOMPATIBLE_POLICY"),
            (&device.repo.join("missing"), 7, "POLICY_UNAVAILABLE"),
        ] {
            let wrong = Session {
                policy: location,
                ..session.clone()
            };
            let denied = wrong.context(COORDINATOR, &["--list-handoffs"], exit);
            assert_eq!(denied["error"]["code"], code);
            assert!(!denied.to_string().contains(text(&third["id"])));
        }
    });
}

#[test]
#[ignore = "requires pinned Dolt, the policy commit, Git, local TCP and Linux pidfds"]
fn record_handoff_preserves_task_schema_across_sessions() {
    let schema = json!({
        "name": "hivetask-rpi-lite",
        "artifacts": ["plan.md", "result.md"],
        "skills": ["hivetask-rpi-lite", "copy-review"]
    });
    const DOCUMENT: &str = "01900000-0000-7000-8000-000000000012";
    let markdown = "# Result\n\nBoth totals match.";
    let seed = format!(
        "INSERT INTO task_schemas VALUES ('{ISSUE}', '{schema}');
         INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
         VALUES ('{DOCUMENT}', 'report', 'result.md', '{markdown}', 'author', '{REV}', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6));
         INSERT INTO artifact_issues VALUES ('{DOCUMENT}', '{ISSUE}');
         INSERT INTO task_artifacts VALUES ('{ISSUE}',1,'{DOCUMENT}');"
    );
    fixture(&seed, |device, _, policy, _| {
        let session = Session::open(device, policy, "#1");
        let shown = session.show();
        assert_eq!(shown["data"]["task"]["schema"], schema);
        let steps = &shown["data"]["task"]["next_steps"];
        let actions = steps.as_array().unwrap();
        assert!(
            actions
                .iter()
                .any(|s| text(s).contains("config task-schema --snapshot"))
        );
        assert!(actions.iter().any(|s| text(s).contains("task claim")));
        assert!(!session.discover().to_string().contains("copy-review"));
        let denied = session.context(ORIGINAL, &["--area", OTHER_AREA], 2);
        assert_eq!(denied["error"]["code"], "INVALID_ARGUMENT");
        assert!(!denied.to_string().contains("copy-review"));
        let snapshot = device.fixture.0.join("schema.json");
        fs::write(&snapshot, shown["data"]["task"]["schema"].to_string()).unwrap();
        let inspect = || {
            session.run(
                &[
                    "config",
                    "task-schema",
                    "--snapshot",
                    path(&snapshot),
                    "--include-skills",
                    "--host-skill",
                    "missing:copy-review",
                ],
                0,
            )
        };
        let enabled = inspect();
        assert_eq!(enabled["data"]["host_skills"]["copy-review"], "missing");
        assert!(enabled["data"]["bundled_skills"]["hivetask-rpi-lite"].is_string());

        let defaults = device.fixture.dir("config/hive").join("config.yml");
        fs::write(
            &defaults,
            "version: 1\ndisabled_task_schemas: [hivetask-rpi-lite]\n",
        )
        .unwrap();
        let disabled = inspect();
        assert_eq!(disabled["data"]["schema"], schema);
        assert_eq!(
            disabled["data"]["disabled_skills"],
            json!(["hivetask-rpi-lite"])
        );
        assert_eq!(disabled["data"]["bundled_skills"], json!({}));
        let linked = text(&shown["data"]["artifacts"]["items"][0]);
        assert_eq!(linked, DOCUMENT);
        let read = session.run(
            &[
                "artifact",
                "show",
                linked,
                "--scope",
                &format!("task:{ISSUE}"),
            ],
            0,
        );
        assert_eq!(read["data"]["artifact"]["body"], markdown);
        for actor in [ORIGINAL, REPLACEMENT] {
            let fresh = Session::open(device, policy, ISSUE);
            let context = fresh.context(actor, &[], 0);
            assert_eq!(
                context["context"]["db_commit"],
                shown["context"]["db_commit"]
            );
            assert_eq!(section(&context, "task")["record"]["schema"], schema);
            assert_eq!(section(&context, "task")["record"]["next_steps"], *steps);
            let documents = json!([
                {"name":"plan.md","state":"unwritten"},
                {"name":"result.md","state":"bound","artifact_id":DOCUMENT,"revision":REV}
            ]);
            assert_eq!(shown["data"]["task"]["documents"], documents);
            assert_eq!(section(&context, "task")["record"]["documents"], documents);
            assert_eq!(context.to_string().matches("copy-review").count(), 1);
            let used = context["data"]["inline_bytes"].as_u64().unwrap();
            assert!(used >= schema.to_string().len() as u64);
            let tight = fresh.context(actor, &["--budget", &(used - 1).to_string()], 2);
            assert_eq!(tight["error"]["code"], "CONTEXT_LIMIT");
            assert!(!tight.to_string().contains("copy-review"));
        }
        fs::remove_file(defaults).unwrap();
        assert_eq!(inspect()["data"], enabled["data"]);
        assert_eq!(session.show(), shown);
    });
}
