use super::{Sandbox, Value, assert_json_failure, fs};
use serde_json::json;

fn assert_pause_guidance(data: &Value) {
    let steps = data["next_steps"]
        .as_array()
        .expect("Skill problems need next_steps");
    assert!(steps.iter().all(Value::is_string));
    assert!(
        steps
            .iter()
            .any(|step| step.as_str().unwrap().to_lowercase().contains("pause")),
        "{data}"
    );
}

fn preview(sandbox: &Sandbox, selection: &[&str]) -> Value {
    let args = [&["config", "task-schema", "--json"][..], selection].concat();
    let output = sandbox.run(&args);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{args:?}: {result}");
    assert_eq!(result["command"], "config task-schema");
    result["data"].clone()
}

#[test]
fn builtins_have_independent_defaults_and_local_settings() {
    let sandbox = Sandbox::new();
    let full = ["--builtin", "hivetask-rpi"];
    let lite = ["--builtin", "hivetask-rpi-lite"];
    assert_eq!(
        preview(&sandbox, &full)["schema"],
        json!({
            "name":"hivetask-rpi",
            "artifacts":["research.md","plan.md","implementation.md","review.md"],
            "skills":["hivetask-rpi"]
        })
    );
    let small = preview(&sandbox, &lite);
    assert_eq!(small["schema"]["skills"], json!(["hivetask-rpi-lite"]));
    assert_eq!(
        small["schema"]["artifacts"],
        json!(["plan.md", "result.md"])
    );
    sandbox.assert_empty();

    fs::create_dir(sandbox.0.join("hive")).unwrap();
    let config = sandbox.0.join("hive/config.yml");
    fs::write(
        &config,
        "version: 1\ndisabled_task_schemas: [hivetask-rpi]\n",
    )
    .unwrap();
    let args = [
        "config",
        "task-schema",
        "--json",
        "--builtin",
        "hivetask-rpi",
    ];
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "config task-schema",
        "INVALID_CONFIG",
        2,
    );
    assert_eq!(preview(&sandbox, &lite), small);
    fs::write(
        &config,
        "version: 1\ndisabled_task_schemas: [hivetask-rpi, hivetask-rpi-lite]\n",
    )
    .unwrap();
    fs::write(
        sandbox.0.join("a.yml"),
        "name: custom\nartifacts: [결과.md]\nskills: [custom, hivetask-rpi]\n",
    )
    .unwrap();
    let lite_args = [
        "config",
        "task-schema",
        "--json",
        "--builtin",
        "hivetask-rpi-lite",
    ];
    assert_json_failure(
        &sandbox.run(&lite_args),
        &lite_args,
        "config task-schema",
        "INVALID_CONFIG",
        2,
    );
    let custom = preview(&sandbox, &["--file", "a.yml"]);
    assert_eq!(custom["disabled_skills"], json!(["hivetask-rpi"]));
    assert_eq!(
        custom["schema"]["skills"],
        json!(["custom", "hivetask-rpi"])
    );
    fs::write(&config, "version: 1\ndisabled_task_schemas: []\n").unwrap();
    assert_eq!(preview(&sandbox, &lite), small);
    assert_eq!(
        preview(&sandbox, &["--file", "a.yml"])["disabled_skills"],
        json!([])
    );
    fs::write(&config, "version: 1\ndisabled_task_schemas: [typo]\n").unwrap();
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "config task-schema",
        "INVALID_CONFIG",
        2,
    );
}

#[test]
fn effective_definition_is_self_contained_and_uses_one_skill_list() {
    let sandbox = Sandbox::new();
    let path = sandbox.0.join("check.yml");
    let source = "name: investigate\nartifacts: [questions.md, findings.md]\nskills: [research]\n";
    fs::write(&path, source).unwrap();
    let original = preview(
        &sandbox,
        &["--file", "check.yml", "--skill", "accessibility-review"],
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    fs::write(&path, source.replace("questions.md", "plan.md")).unwrap();
    let updated = preview(&sandbox, &["--file", "check.yml"]);
    assert_eq!(
        updated["schema"]["artifacts"],
        json!(["plan.md", "findings.md"])
    );
    assert_eq!(
        original["schema"],
        json!({
            "name":"investigate", "artifacts":["questions.md","findings.md"],
            "skills":["research","accessibility-review"]
        })
    );
    assert_eq!(preview(&sandbox, &["--file", "~/check.yml"]), updated);
    for input in [
        "~/check.yml/",
        "~/check.yml/.",
        "check.yml/",
        "check.yml/.",
        "missing/check.yml",
        "missing.yml",
    ] {
        let args = ["config", "task-schema", "--json", "--file", input];
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            "config task-schema",
            "INVALID_CONFIG",
            2,
        );
    }
    fs::remove_file(path).unwrap();
    sandbox.assert_empty();
}

#[test]
fn invalid_definitions_fail_before_any_workspace_access() {
    let sandbox = Sandbox::new();
    let args = [
        "config",
        "task-schema",
        "--json",
        "--file",
        "a.yml",
        "--skill",
        "extra",
    ];
    let path = sandbox.0.join("a.yml");
    for invalid in [
        "name: test\nartifacts: []\nskills: [work]",
        "name: test\nartifacts: [one.md]\nskills: [work, work]",
        "name: test\nartifacts: [one.md]\nskills: [' ']",
        "name: test\nartifacts: [one.md]\nskills: [work",
        "name: test\nartifacts: [one.md, one.md]\nskills: [work]",
        "name: test\nartifacts: [dir/file.md]\nskills: [work]",
        "name: test\nartifacts: ['..\\file.md']\nskills: [work]",
        "name: test\nartifacts: [.md]\nskills: [work]",
        "name: test\nartifacts: [one.md]\nskills: []",
        "name: test\nartifacts: [one.md]\nskills: [extra]",
        "name: test\nartifacts: [one.md]\nskills: [work]\nsteps: []",
        "name: hivetask-rpi\nartifacts: [one.md]\nskills: [work]",
        "name: test\nname: other\nartifacts: [one.md]\nskills: [work]",
    ] {
        fs::write(&path, invalid).unwrap();
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            "config task-schema",
            "INVALID_CONFIG",
            2,
        );
    }
    fs::remove_file(path).unwrap();
    sandbox.assert_empty();
}

#[test]
fn a_new_session_reads_only_the_pinned_definition_and_current_host_report() {
    let sandbox = Sandbox::new();
    let source = sandbox.0.join("source.yml");
    fs::write(
        &source,
        "name: support\nartifacts: [findings.md]\nskills: [triage]\n",
    )
    .unwrap();
    let first = preview(
        &sandbox,
        &["--file", "source.yml", "--skill", "accessibility"],
    );
    let snapshot = sandbox.0.join("saved.json");
    fs::write(&snapshot, serde_json::to_vec(&first["schema"]).unwrap()).unwrap();
    fs::remove_file(source).unwrap();

    let resumed = preview(
        &sandbox,
        &[
            "--snapshot",
            "saved.json",
            "--host-skill",
            "loaded:triage",
            "--host-skill",
            "missing:accessibility",
        ],
    );
    assert_eq!(resumed["schema"], first["schema"]);
    assert_pause_guidance(&resumed);
    assert_eq!(
        resumed["host_skills"],
        json!({"triage":"loaded","accessibility":"missing"})
    );
    let next = preview(&sandbox, &["--snapshot", "saved.json"]);
    assert_eq!(next, first);
    assert_eq!(next["host_skills"], json!({}));
    let conflict = preview(
        &sandbox,
        &[
            "--snapshot",
            "saved.json",
            "--host-skill",
            "version-mismatch:triage",
            "--host-skill",
            "conflict:accessibility",
        ],
    );
    assert_eq!(
        conflict["host_skills"],
        json!({"triage":"version-mismatch","accessibility":"conflict"})
    );
    assert_eq!(conflict["schema"], first["schema"]);
    assert_pause_guidance(&conflict);
    fs::remove_file(snapshot).unwrap();
    sandbox.assert_empty();
}

#[test]
fn disabling_a_builtin_preserves_the_snapshot_even_when_the_host_loaded_it() {
    let sandbox = Sandbox::new();
    let original = preview(&sandbox, &["--builtin", "hivetask-rpi-lite"]);
    fs::write(sandbox.0.join("saved.json"), original["schema"].to_string()).unwrap();
    fs::create_dir(sandbox.0.join("hive")).unwrap();
    fs::write(
        sandbox.0.join("hive/config.yml"),
        "version: 1\ndisabled_task_schemas: [hivetask-rpi-lite]\n",
    )
    .unwrap();
    let resumed = preview(
        &sandbox,
        &[
            "--snapshot",
            "saved.json",
            "--host-skill",
            "loaded:hivetask-rpi-lite",
        ],
    );
    assert_eq!(resumed["schema"], original["schema"]);
    assert_pause_guidance(&resumed);
    assert_eq!(resumed["disabled_skills"], json!(["hivetask-rpi-lite"]));
    assert_eq!(resumed["host_skills"]["hivetask-rpi-lite"], "loaded");
}

#[test]
fn handoff_rejects_reinterpretation_or_inconsistent_host_observations() {
    let sandbox = Sandbox::new();
    let path = sandbox.0.join("saved.json");
    let valid = json!({"name":"local","artifacts":["a.md"],"skills":["work"]});
    fs::write(&path, valid.to_string()).unwrap();
    for extra in [
        &["--skill", "edit"][..],
        &["--builtin", "hivetask-rpi"],
        &["--file", "saved.json"],
        &["--host-skill", "loaded:other"],
        &["--host-skill", "auto:work"],
        &[
            "--host-skill",
            "loaded:work",
            "--host-skill",
            "missing:work",
        ],
    ] {
        let args = [
            &[
                "--json",
                "config",
                "task-schema",
                "--snapshot",
                "saved.json",
            ][..],
            extra,
        ]
        .concat();
        assert!(!sandbox.run(&args).status.success(), "{args:?}");
    }
    for bad in [
        json!(["local", ["a.md"], ["work"]]),
        json!({"schema":valid,"host_skills":{"work":"loaded"}}),
        json!({"name":"local","artifacts":["../a.md"],"skills":["work"]}),
        json!({"name":"local","artifacts":["a.md"],"skills":[]}),
        json!({"name":"local","artifacts":["a.md"],"skills":["work","work"]}),
    ] {
        fs::write(&path, bad.to_string()).unwrap();
        let args = [
            "--json",
            "config",
            "task-schema",
            "--snapshot",
            "saved.json",
        ];
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            "config task-schema",
            "INVALID_CONFIG",
            2,
        );
    }
}

#[test]
fn effective_schema_must_be_readable_after_json_escaping() {
    let sandbox = Sandbox::new();
    let path = sandbox.0.join("source.yml");
    let quotes = "\"".repeat(33_000);
    fs::write(
        path,
        format!("name: test\nartifacts: [a.md]\nskills: ['{quotes}']\n"),
    )
    .unwrap();
    let args = ["--json", "config", "task-schema", "--file", "source.yml"];
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "config task-schema",
        "INVALID_CONFIG",
        2,
    );
}

#[test]
fn only_referenced_and_enabled_skill_sources_travel_with_the_preview() {
    let sandbox = Sandbox::new();
    let full = "hivetask-rpi";
    let lite = "hivetask-rpi-lite";
    assert!(
        preview(&sandbox, &["--builtin", full])
            .get("bundled_skills")
            .is_none()
    );
    for name in [full, lite] {
        let result = preview(&sandbox, &["--builtin", name, "--include-skills"]);
        let bundled = result["bundled_skills"].as_object().unwrap();
        assert_eq!(bundled.len(), 1);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/skills")
            .join(name)
            .join("SKILL.md");
        assert_eq!(bundled[name], fs::read_to_string(path).unwrap());
        assert_eq!(result["host_skills"], json!({}));
    }
    sandbox.assert_empty();

    let custom = json!({"name":"support","artifacts":["report.md"],"skills":["support",full,lite]});
    fs::write(sandbox.0.join("custom.json"), custom.to_string()).unwrap();
    fs::create_dir(sandbox.0.join("hive")).unwrap();
    for (off, on) in [
        (vec![lite], vec![full]),
        (vec![full], vec![lite]),
        (vec![full, lite], vec![]),
        (vec![], vec![full, lite]),
    ] {
        fs::write(
            sandbox.0.join("hive/config.yml"),
            format!("version: 1\ndisabled_task_schemas: {}\n", json!(off)),
        )
        .unwrap();
        for input in ["--snapshot", "--file"] {
            let result = preview(&sandbox, &[input, "custom.json", "--include-skills"]);
            assert_eq!(result["schema"], custom);
            assert_eq!(result["disabled_skills"], json!(off));
            let sources = result["bundled_skills"].as_object().unwrap();
            assert_eq!(sources.len(), on.len());
            assert!(on.iter().all(|name| sources.contains_key(*name)));
        }
    }
}
