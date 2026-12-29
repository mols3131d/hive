//! Synthetic acceptance across fresh CLI processes. The fixture supplies
//! observations about execution stops and Skills, never a real host session.
use super::*;

const FULL: &str = "hivetask-rpi";
const LITE: &str = "hivetask-rpi-lite";

fn request_id() -> String {
    fs::read_to_string("/proc/sys/kernel/random/uuid")
        .unwrap()
        .trim()
        .to_owned()
}

fn observed() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let t = time::OffsetDateTime::from_unix_timestamp(now.as_secs() as i64).unwrap();
    format!(
        "{}T{:02}:{:02}:{:02}.{:06}Z",
        t.date(),
        t.hour(),
        t.minute(),
        t.second(),
        now.subsec_micros()
    )
}

fn create(
    d: &Device,
    area: &str,
    title: &str,
    options: &[&str],
    request: &str,
    exit: i32,
) -> Value {
    d.hive(
        &d.repo,
        &[
            AGENT,
            &[
                "task",
                "create",
                "--area",
                area,
                "--title",
                title,
                "--type",
                "task",
                "--actor",
                ACTOR,
                "--request-id",
                request,
            ],
            options,
        ]
        .concat(),
        exit,
    )
}

fn change(d: &Device, task: &str, actor: &str, action: &str, args: &[&str], exit: i32) -> Value {
    // Linking a new document can advance the Task independently of transitions.
    let current = issue(d, &d.repo, task);
    let expected = format!("{task}={}", text(&current["revision"]));
    let out = d.hive(
        &d.repo,
        &[
            AGENT,
            &[
                "task",
                action,
                task,
                "--area",
                AREA,
                "--actor",
                actor,
                "--if-match",
                &expected,
                "--request-id",
                &request_id(),
            ],
            args,
        ]
        .concat(),
        exit,
    );
    if exit != 0 {
        assert_eq!(issue(d, &d.repo, task), current);
        return out["error"].clone();
    }
    assert_eq!(out["data"]["outcome"], "confirmed");
    let result = &out["data"]["result"];
    assert_eq!(result["task_id"], task);
    assert_ne!(current["revision"], result["task_revision"]);
    assert_eq!(issue(d, &d.repo, task)["revision"], result["task_revision"]);
    result.clone()
}

fn submit(d: &Device, task: &str, holder: &str, claim: &str, body: &str) -> Value {
    let file = d.fixture.0.join("submission.md");
    fs::write(&file, body).unwrap();
    let result = change(
        d,
        task,
        holder,
        "submit",
        &[
            "--holder",
            holder,
            "--claim",
            claim,
            "--stop-evidence",
            &request_id(),
            "--stop-source-ref",
            "fixture",
            "--stopped-at",
            &observed(),
            "--evidence",
            "synthetic-comparison",
            "--file",
            path(&file),
        ],
        0,
    );
    assert_eq!(result["status"], "review");
    assert!(
        d.hive(&d.repo, &["task", "show", task], 0)["data"]
            .get("claim_id")
            .is_none()
    );
    result["transition_id"].clone()
}

fn review(d: &Device, task: &str, submission: &Value, action: &str, body: &str) -> Value {
    let file = d.fixture.0.join("review.md");
    fs::write(&file, body).unwrap();
    change(
        d,
        task,
        "reviewer",
        action,
        &[
            "--submission",
            text(submission),
            "--approval",
            &request_id(),
            "--reviewer-ref",
            "reviewer",
            "--reviewed-at",
            &observed(),
            "--file",
            path(&file),
        ],
        0,
    )
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn two_rpi_tasks_keep_independent_plans_through_rework_and_completion() {
    let d = Device::new("plans");
    let cwd = &d.repo;
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let external = cwd.join("external-ticket.md");
    fs::write(&external, "# Ticket 42\nOpen\n").unwrap();
    let before = tree(cwd);
    let (first, second) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let start = |title, number| {
            let created = create(&d, AREA, title, &["--builtin", FULL], &request_id(), 0);
            let id = text(&created["data"]["result"]["task_id"]);
            let shown = issue(&d, cwd, &format!("#{number}"));
            assert_eq!(shown["id"], id);
            assert_eq!(
                shown["schema"],
                json!({"name":FULL,"skills":[FULL],
                "artifacts":["research.md","plan.md","implementation.md","review.md"]})
            );
            id.to_owned()
        };
        (start("Compare totals", 2), start("Publish comparison", 3))
    });
    assert_ne!(first, second);
    // No CLI operation adds a shared Resource link. Seed only these links while stopped.
    d.sql(&root,&format!("INSERT INTO resources VALUES ('{ABSENT}', 'issue', 'Ticket 42', 'file://{}', '{REV}');
        INSERT INTO issue_resources VALUES ('{first}','{ABSENT}'), ('{second}','{ABSENT}');
        CALL DOLT_COMMIT('-am','Link synthetic ticket','--author','Synthetic <fixture@example.invalid>');",path(&external)));
    let (plan, other, finding, old_claim) = with_running(&d, &root, |_| {
        for task in [&first, &second] {
            assert_eq!(
                d.hive(cwd, &["task", "show", task], 0)["data"]["resources"]["items"],
                json!([ABSENT])
            );
        }
        let criteria = d.fixture.0.join("criteria.md");
        fs::write(&criteria, "Count each source ID once.").unwrap();
        change(
            &d,
            &first,
            ACTOR,
            "update",
            &["--acceptance-file", path(&criteria)],
            0,
        );
        change(&d, &first, ACTOR, "select", &[], 0);
        let claimed = change(&d, &first, ACTOR, "claim", &["--holder", "first"], 0);
        let conflict = change(&d, &first, ACTOR, "claim", &["--holder", "replacement"], 5);
        assert_eq!(conflict["code"], "CLAIM_CONFLICT");
        let save_doc = |task, name, body| save(&d, &named(&d, task, name, body));
        save_doc(&first, "research.md", "# One source can retry");
        let plan = save_doc(&first, "plan.md", "# Sum every row");
        let other = save_doc(&second, "plan.md", "# Publish after approval");
        assert_ne!(
            plan["result"]["artifact_id"],
            other["result"]["artifact_id"]
        );
        save_doc(&first, "implementation.md", "# Summed all three rows");
        let submitted = submit(
            &d,
            &first,
            "first",
            text(&claimed["claim_id"]),
            "Three rows counted",
        );
        let body = "# Duplicate total\n\nSource A appears twice. Count it only once.";
        let finding = save_doc(&first, "review.md", body);
        assert_eq!(read(&d, &first, &finding), body);
        assert_eq!(
            review(&d, &first, &submitted, "request-changes", body)["status"],
            "todo"
        );
        (plan, other, finding, claimed["claim_id"].clone())
    });

    with_running(&d, &root, |_| {
        let resumed = d.hive(cwd, &["--agent", "task", "show", "#2"], 0);
        let task = &resumed["data"]["task"];
        assert_eq!(task["id"], first);
        assert_eq!(task["schema"]["skills"], json!([FULL]));
        assert_eq!(task["documents"][1], bound("plan.md", &plan));
        assert_eq!(task["documents"][3], bound("review.md", &finding));
        let scope = format!("task:{}", text(&task["id"]));
        let review_id = text(&task["documents"][3]["artifact_id"]);
        let report = d.hive(
            cwd,
            &["--agent", "artifact", "show", review_id, "--scope", &scope],
            0,
        );
        assert_eq!(
            report["data"]["artifact"]["revision"],
            task["documents"][3]["revision"]
        );
        assert!(text(&report["data"]["artifact"]["body"]).contains("Count it only once"));
        let next = change(&d, &first, ACTOR, "claim", &["--holder", "replacement"], 0);
        assert_ne!(next["claim_id"], old_claim);
        let edit = |index: usize, body: &str| {
            let id = text(&task["documents"][index]["artifact_id"]);
            let f = File::open(&d, cwd, &["edit", "artifact", id, "--scope", &scope]);
            f.edit(|_| {}, body);
            approve(&d, &f, "artifact.update-for-task")
        };
        let update = edit(1, "# Sum once per source ID");
        let stale = edit(1, "# Ignore review");
        let revised = &apply(&d, cwd, &[], &[&update], 0)[0];
        assert_eq!(
            revised["result"]["artifact_id"],
            plan["result"]["artifact_id"]
        );
        assert_ne!(
            revised["result"]["artifact_revision"],
            plan["result"]["artifact_revision"]
        );
        let snapshot = d.hive(cwd, &["task", "show", &first], 0);
        assert_eq!(
            apply(&d, cwd, &[], &[&stale], 5)[0]["error"]["code"],
            "STALE_REVISION"
        );
        assert_eq!(snapshot, d.hive(cwd, &["task", "show", &first], 0));
        let fix = edit(2, "# Counted A and B once each");
        apply(&d, cwd, &[], &[&fix], 0);
        let submitted = submit(
            &d,
            &first,
            "replacement",
            text(&next["claim_id"]),
            "Two sources counted",
        );
        assert_eq!(
            review(&d, &first, &submitted, "accept", "Checked two unique IDs.")["status"],
            "done"
        );
        assert_eq!(issue(&d, cwd, &first)["status"], "done");
        assert_eq!(read(&d, &first, revised), "# Sum once per source ID");
        assert_eq!(
            read(&d, &first, &finding),
            "# Duplicate total\n\nSource A appears twice. Count it only once."
        );
        let untouched = issue(&d, cwd, &second);
        assert_eq!(untouched["status"], "backlog");
        assert_eq!(untouched["revision"], other["result"]["target_revision"]);
        assert_eq!(read(&d, &second, &other), "# Publish after approval");
    });
    let original = d.sql(
        &root,
        &format!(
            "SELECT body,revision FROM artifacts AS OF '{}' WHERE id='{}'",
            text(&plan["confirmed_commit"]),
            text(&plan["result"]["artifact_id"])
        ),
    );
    assert_eq!(original["rows"][0]["body"], "# Sum every row");
    assert_eq!(
        original["rows"][0]["revision"],
        plan["result"]["artifact_revision"]
    );
    let mut after = tree(cwd);
    after.retain(|path, _| !path.starts_with(".local/hive") && path != Path::new(".local"));
    assert_eq!(before, after);
}

#[test]
#[ignore = "requires pinned Dolt, native Git, local TCP and Linux pidfds"]
fn lite_and_custom_snapshots_survive_disablement_and_changed_request_retries() {
    let d = Device::new("skills");
    let cwd = &d.repo;
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let config = d.fixture.dir("config/hive").join("config.yml");
    let disable = |names: &str| {
        fs::write(
            &config,
            format!("version: 1\ndisabled_task_schemas: [{names}]\n"),
        )
        .unwrap()
    };
    let file = d.fixture.0.join("custom.yml");
    let definition = "name: audit\nartifacts: [findings.md]\nskills: [audit]\n";
    fs::write(&file, definition).unwrap();
    let request = request_id();
    let custom = |exit| {
        create(
            &d,
            OTHER_AREA,
            "Audit",
            &[
                "--schema-file",
                path(&file),
                "--skill",
                "copy-review",
                "--skill",
                "accessibility",
            ],
            &request,
            exit,
        )
    };
    let (lite, plan, original, finding) = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        disable(FULL);
        let created = create(
            &d,
            AREA,
            "Small fix",
            &["--builtin", LITE],
            &request_id(),
            0,
        );
        let lite = text(&created["data"]["result"]["task_id"]);
        let plan = save(&d, &named(&d, lite, "plan.md", "# Verify headings"));
        let saved = issue(&d, cwd, "#2");
        assert_eq!(saved["id"], lite);
        assert_eq!(
            saved["schema"],
            json!({"name":LITE,"artifacts":["plan.md","result.md"],"skills":[LITE]})
        );
        disable(&format!("{FULL}, {LITE}"));
        for pair in [FULL, LITE] {
            let denied = create(&d, AREA, "Disabled", &["--builtin", pair], &request_id(), 2);
            assert_eq!(denied["error"]["code"], "INVALID_CONFIG");
        }
        let created = custom(0);
        assert_eq!(created["data"]["outcome"], "confirmed");
        assert_eq!(created["data"]["result"]["number"], 3);
        let task = text(&created["data"]["result"]["task_id"]);
        let draft = File::open(
            &d,
            cwd,
            &[
                "new",
                "artifact",
                "--area",
                OTHER_AREA,
                "--scope",
                &format!("task:{task}"),
                "--name",
                "findings.md",
                "--title",
                "Audit result",
            ],
        );
        draft.edit(|_| {}, "# Findings\n\nSecond heading lacks a label.");
        let saved = d.hive(
            cwd,
            &[
                "--agent",
                "draft",
                "apply",
                "--actor",
                ACTOR,
                "--area",
                OTHER_AREA,
                "--item",
                &draft.request,
            ],
            0,
        );
        let finding = &saved["data"]["items"][0];
        assert_eq!(finding["outcome"], "confirmed");
        (lite.to_owned(), plan, created, finding.clone())
    });
    with_running(&d, &root, |_| {
        let replay = custom(0);
        for key in ["confirmed_commit", "result"] {
            assert_eq!(replay["data"][key], original["data"][key]);
        }
        assert_eq!(replay["data"]["outcome"], "replayed");
        let before = d.hive(cwd, &["task", "show", "#3"], 0);
        fs::write(&file, definition.replace("findings.md", "other.md")).unwrap();
        assert_eq!(custom(5)["error"]["code"], "REQUEST_CONFLICT");
        fs::remove_file(&file).unwrap();
        assert_eq!(before, d.hive(cwd, &["task", "show", "#3"], 0));
        let audit = &before["data"]["task"];
        assert_eq!(audit["id"], original["data"]["result"]["task_id"]);
        assert_eq!(audit["area_id"], OTHER_AREA);
        assert_eq!(
            audit["schema"],
            json!({"name":"audit","artifacts":["findings.md"],"skills":["audit","copy-review","accessibility"]})
        );
        let inspect = |record: &Value, observation: &str| {
            let snapshot = d.fixture.0.join("snapshot.json");
            fs::write(&snapshot, record["schema"].to_string()).unwrap();
            let out = d.hive(
                cwd,
                &[
                    "config",
                    "task-schema",
                    "--snapshot",
                    path(&snapshot),
                    "--include-skills",
                    "--host-skill",
                    observation,
                ],
                0,
            );
            assert_eq!(out["data"]["schema"], record["schema"]);
            assert_eq!(out["data"]["bundled_skills"], json!({}));
            out["data"].clone()
        };
        let missing = inspect(audit, "missing:copy-review");
        assert_eq!(missing["host_skills"], json!({"copy-review":"missing"}));
        assert_eq!(audit["documents"][0], bound("findings.md", &finding));
        assert_eq!(
            read(&d, text(&audit["id"]), &finding),
            "# Findings\n\nSecond heading lacks a label."
        );
        let saved = issue(&d, cwd, &lite);
        let disabled = inspect(&saved, "loaded:hivetask-rpi-lite");
        assert_eq!(disabled["disabled_skills"], json!([LITE]));
        assert_eq!(saved["documents"][0], bound("plan.md", &plan));
        assert_eq!(read(&d, &lite, &plan), "# Verify headings");
        assert_eq!(before, d.hive(cwd, &["task", "show", "#3"], 0));
    });
}
