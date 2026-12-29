//! Exercise the same reviewed snapshot across process boundaries.
use super::*;

fn saved_task(d: &Device, cwd: &Path, selector: &str) -> Value {
    d.hive(cwd, &["task", "show", selector], 0)["data"]["task"].clone()
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn task_creation_binds_the_effective_schema_and_revalidates_local_settings() {
    let d = Device::new("task-schema");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let source = cwd.join("custom.yml");
        fs::write(
            &source,
            "name: audit\nartifacts: [a.md, b.md]\nskills: [audit]\n",
        )
        .unwrap();
        let task = File::open(
            &d,
            cwd,
            &[
                "new",
                "task",
                "--title",
                "Audit",
                "--schema-file",
                "custom.yml",
                "--skill",
                "extra",
            ],
        );
        fs::remove_file(source).unwrap();
        task.edit(
            |h| {
                assert_eq!(h["version"], 2);
                assert_eq!(h["record"], "task");
                h["acceptance_criteria"] = json!("Accepted");
            },
            "Audit body",
        );
        let schema = json!({"name":"audit","artifacts":["a.md","b.md"],"skills":["audit","extra"]});
        let report = status(&d, cwd, &[]);
        assert_eq!(task.item(&report)["request"]["content"]["schema"], schema);
        let approved = task.decision(&d, &report, "task.create", "allow");
        task.edit(
            |h| h["schema"]["artifacts"] = json!(["b.md", "a.md"]),
            "Audit body",
        );
        apply(&d, cwd, &[], &[&approved], 7);
        task.edit(|h| h["schema"] = schema.clone(), "Audit body");
        let saved = apply(&d, cwd, &[], &[&approved], 0);
        assert_eq!(saved[0]["result"]["number"], 2);
        assert_eq!(saved_task(&d, cwd, "#2")["schema"], schema);
        assert_eq!(
            apply(&d, cwd, &[], &[&approved], 0)[0]["outcome"],
            "replayed"
        );
        task.edit(
            |h| h["schema"]["skills"] = json!(["audit", "changed"]),
            "Audit body",
        );
        assert_eq!(task.item(&status(&d, cwd, AGENT))["state"], "conflict");
        assert_eq!(
            apply(&d, cwd, AGENT, &[&task.request], 5)[0]["error"]["code"],
            "REQUEST_CONFLICT"
        );

        let lite = File::open(
            &d,
            cwd,
            &[
                "new",
                "task",
                "--title",
                "Lite",
                "--builtin",
                "hivetask-rpi-lite",
            ],
        );
        let config = d.fixture.0.join("config/hive/config.yml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            "version: 1\ndisabled_task_schemas: [hivetask-rpi-lite]\n",
        )
        .unwrap();
        assert_eq!(lite.item(&status(&d, cwd, AGENT))["state"], "blocked");
        apply(&d, cwd, AGENT, &[&lite.request], 2);
        fs::remove_file(config).unwrap();
        assert_eq!(
            apply(&d, cwd, AGENT, &[&lite.request], 0)[0]["result"]["number"],
            3
        );
        assert_eq!(
            saved_task(&d, cwd, "#3")["schema"]["name"],
            "hivetask-rpi-lite"
        );
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn task_creation_direct_retry_and_legacy_edit() {
    let d = Device::new("direct");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let args = [
            "--agent",
            "task",
            "create",
            "--type",
            "bug",
            "--title",
            "Direct",
            "--actor",
            ACTOR,
            "--request-id",
            REQUEST,
            "--schema-file",
            "custom.yml",
            "--skill",
            "extra",
        ];
        let source = cwd.join("custom.yml");
        let set = |names: &str| {
            fs::write(
                &source,
                format!("name: audit\nartifacts: [{names}]\nskills: [audit]\n"),
            )
            .unwrap()
        };
        for invalid in ["a.md, a.md", "../a.md", "a.txt"] {
            set(invalid);
            d.error(cwd, &args, 2, "INVALID_CONFIG");
        }
        set("a.md");
        let preview = d.hive(cwd, &[&args[..], &["--preview"]].concat(), 0);
        let request = &preview["data"]["request"];
        let fingerprint = json!([
            3,
            "issue.create",
            workspace,
            AREA,
            ACTOR,
            "bug",
            "Direct",
            null,
            null,
            ["audit", ["a.md"], ["audit", "extra"]]
        ]);
        assert_eq!(
            request["binding"]["fingerprint"],
            format!("{:x}", Sha256::digest(fingerprint.to_string()))
        );
        let created = d.hive(cwd, &args, 0);
        assert_eq!(created["data"]["result"]["number"], 2);
        assert_eq!(
            saved_task(&d, cwd, "#2")["schema"],
            request["content"]["schema"]
        );
        set("b.md");
        d.error(cwd, &args, 5, "REQUEST_CONFLICT");
        set("a.md");
        assert_eq!(d.hive(cwd, &args, 0)["data"]["outcome"], "replayed");

        let legacy = File::open(&d, cwd, &["edit", "task", "#1"]);
        legacy.edit(
            |h| {
                h["version"] = json!(1);
                h["record"] = json!("issue");
            },
            "Legacy edit",
        );
        let stale = File::open(&d, cwd, &["edit", "task", ISSUE]);
        stale.edit(|_| {}, "Stale");
        apply(&d, cwd, AGENT, &[&legacy.request], 0);
        assert_eq!(
            apply(&d, cwd, AGENT, &[&stale.request], 5)[0]["error"]["code"],
            "STALE_REVISION"
        );
        assert_eq!(saved_task(&d, cwd, "#1")["body"], "Legacy edit");
        assert!(saved_task(&d, cwd, "#1").get("schema").is_none());
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn task_creation_explicit_review_binds_body_and_ordered_skills() {
    let d = Device::new("explicit");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        let body = cwd.join("body.md");
        fs::write(&body, "First").unwrap();
        let args = [
            "--workspace",
            path(&root),
            "task",
            "create",
            "--area",
            AREA,
            "--workspace-id",
            &workspace,
            "--database",
            "db",
            "--port",
            port,
            "--actor",
            ACTOR,
            "--request-id",
            REQUEST,
            "--type",
            "feature",
            "--title",
            "Review",
            "--builtin",
            "hivetask-rpi",
            "--file",
            path(&body),
            "--skill",
            "design",
            "--skill",
            "docs",
        ];
        let preview = d.hive(cwd, &[&args[..], &["--preview"]].concat(), 0);
        assert_eq!(
            preview["data"]["request"]["content"]["schema"]["skills"],
            json!(["hivetask-rpi", "design", "docs"])
        );
        let review = [
            "--review-id",
            text(&preview["data"]["review_id"]),
            "--decision",
            "allow",
            "--authorization",
            "once",
            "--issuer-ref",
            "owner",
            "--source-ref",
            "fixture",
            "--evidence-id",
            "review",
            "--evidence-revision",
            "1",
            "--valid-from",
            "2000-01-01T00:00:00Z",
            "--expires-at",
            "2099-01-01T00:00:00Z",
        ];
        let approved = [&args[..], &review[..]].concat();
        fs::write(&body, "Changed").unwrap();
        d.error(cwd, &approved, 7, "AUTHORITY_UNVERIFIED");
        fs::write(&body, "First").unwrap();
        let config = disable_pairs(&d);
        d.error(cwd, &approved, 2, "INVALID_CONFIG");
        fs::remove_file(config).unwrap();
        assert_eq!(d.hive(cwd, &approved, 0)["data"]["outcome"], "confirmed");
        disable_pairs(&d);
        assert_eq!(d.hive(cwd, &approved, 0)["data"]["outcome"], "replayed");
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn task_creation_rejects_an_extra_schema_in_the_introduction_commit() {
    let d = Device::new("extra-schema");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    let request = with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let draft = File::open(
            &d,
            cwd,
            &[
                "new",
                "task",
                "--title",
                "Scoped",
                "--builtin",
                "hivetask-rpi-lite",
            ],
        );
        apply(&d, cwd, AGENT, &[&draft.request], 0);
        draft.request
    });
    // Keep the approved content, counter and receipt intact, but add a
    // second binding to an unrelated Task in the synthetic introduction.
    d.sql(&root, &format!(
        "INSERT INTO task_schemas SELECT '{ISSUE}', schema_json FROM task_schemas LIMIT 1;
         CALL DOLT_COMMIT('--amend', '-am', 'Unexpected binding', '--author', 'Synthetic <fixture@example.invalid>');"
    ));
    with_running(&d, &root, |_| {
        let retry = apply(&d, cwd, AGENT, &[&request], 8);
        assert_eq!(retry[0]["outcome"], "uncertain");
    });
}

fn disable_pairs(d: &Device) -> PathBuf {
    let config = d.fixture.0.join("config/hive/config.yml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        "version: 1\ndisabled_task_schemas: [hivetask-rpi, hivetask-rpi-lite]\n",
    )
    .unwrap();
    config
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn disabled_pair_direct_replay_preserves_the_original_commit() {
    let d = Device::new("disabled-direct");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let create = |id, skill, preview, exit| {
            let mut args = vec![
                "--agent",
                "task",
                "create",
                "--type",
                "task",
                "--title",
                "Direct",
                "--actor",
                ACTOR,
                "--request-id",
                id,
                "--builtin",
                "hivetask-rpi",
                "--skill",
                skill,
            ];
            if preview {
                args.push("--preview");
            }
            d.hive(cwd, &args, exit)
        };
        let created = create(REQUEST, "audit", false, 0);
        disable_pairs(&d);
        let retry = create(REQUEST, "audit", false, 0);
        assert_eq!(retry["data"]["outcome"], "replayed");
        assert_eq!(
            retry["data"]["confirmed_commit"],
            created["data"]["confirmed_commit"]
        );
        assert_eq!(retry["data"]["result"], created["data"]["result"]);
        assert_eq!(
            create(REQUEST, "changed", false, 5)["error"]["code"],
            "REQUEST_CONFLICT"
        );
        for preview in [true, false] {
            assert_eq!(
                create(ABSENT, "audit", preview, 2)["error"]["code"],
                "INVALID_CONFIG"
            );
        }
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git, local TCP and Linux pidfds"]
fn disabled_pair_recorded_draft_stays_readable_and_replayable() {
    let d = Device::new("disabled-draft");
    let root = d.fixture.dir("workspace");
    let workspace = seed(&d, &root);
    let cwd = &d.repo;
    with_running(&d, &root, |port| {
        connect(&d, cwd, &root, &workspace, port);
        let args = [
            "new",
            "task",
            "--title",
            "Lite",
            "--builtin",
            "hivetask-rpi-lite",
        ];
        let draft = File::open(&d, cwd, &args);
        let created = apply(&d, cwd, AGENT, &[&draft.request], 0);
        disable_pairs(&d);
        let report = status(&d, cwd, AGENT);
        let item = draft.item(&report);
        assert_eq!(item["state"], "recorded", "{item}");
        assert_eq!(
            item["request"]["content"]["schema"]["name"],
            "hivetask-rpi-lite"
        );
        let retry = apply(&d, cwd, AGENT, &[&draft.request], 0);
        assert_eq!(retry[0]["outcome"], "replayed");
        assert_eq!(retry[0]["confirmed_commit"], created[0]["confirmed_commit"]);
        d.error(cwd, &[&["draft"][..], &args].concat(), 2, "INVALID_CONFIG");
        draft.edit(
            |h| h["schema"]["skills"] = json!(["hivetask-rpi-lite", "changed"]),
            "",
        );
        assert_eq!(draft.item(&status(&d, cwd, AGENT))["state"], "conflict");
        apply(&d, cwd, AGENT, &[&draft.request], 5);
        draft.edit(|h| h["schema"]["artifacts"] = json!(["other.md"]), "");
        assert_eq!(draft.item(&status(&d, cwd, AGENT))["state"], "blocked");
        apply(&d, cwd, AGENT, &[&draft.request], 2);
    });
}
