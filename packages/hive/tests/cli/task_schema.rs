use super::{Sandbox, Value, assert_json_failure, fs};
use serde_json::json;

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
