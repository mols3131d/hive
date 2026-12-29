use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const REVISION: &str = "1111111111111111111111111111111111111111";
const WORKSPACE: &str = "workspace-fixture";
const PROJECT: &str = "project-fixture";
const BOT: &str = "bot-fixture";
const FILE: &str = "input-fixture.md";

const CONFIGURED_SETUP_ERROR: (&str, i32) = if cfg!(target_os = "linux") {
    ("INVALID_CONFIG", 2)
} else {
    ("NOT_IMPLEMENTED", 7)
};

const READ_COMMANDS: &[(&str, &[&str])] = &[
    ("validate", &["validate"]),
    ("task show", &["task", "show", "#1"]),
];

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time follows the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "hive-cli-{}-{timestamp}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create empty CLI fixture directory");
        Self(path)
    }

    fn run(&self, args: &[impl AsRef<std::ffi::OsStr> + std::fmt::Debug]) -> Output {
        self.run_from(&self.0, args)
    }

    fn run_from(
        &self,
        directory: &std::path::Path,
        args: &[impl AsRef<std::ffi::OsStr> + std::fmt::Debug],
    ) -> Output {
        Command::new(env!("CARGO_BIN_EXE_hive"))
            .args(args)
            .env_clear()
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", &self.0)
            .env("APPDATA", &self.0)
            .current_dir(directory)
            .output()
            .unwrap_or_else(|error| panic!("could not run hive {args:?}: {error}"))
    }

    fn assert_empty(&self) {
        assert!(
            fs::read_dir(&self.0).unwrap().next().is_none(),
            "CLI created files in the empty fixture directory"
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_json_failure(output: &Output, args: &[&str], command: &str, code: &str, exit: i32) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(exit),
        "hive {args:?}\nstdout: {stdout}\nstderr: {stderr}"
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("hive {args:?} did not print one JSON value: {error}\nstdout: {stdout}\nstderr: {stderr}")
    });
    let result = result.as_object().expect("JSON failure is an object");
    assert_eq!(result["schema_version"], 2, "hive {args:?}");
    assert_eq!(result["ok"], false, "hive {args:?}");
    assert_eq!(result["command"], command, "hive {args:?}");
    assert_eq!(result["error"]["code"], code, "hive {args:?}");
    assert!(
        result["error"]["message"]
            .as_str()
            .is_some_and(|message| !message.trim().is_empty()),
        "hive {args:?} omitted a usable error message: {stdout}"
    );
    assert_eq!(result["warnings"], Value::Array(vec![]), "hive {args:?}");
    assert!(!result.contains_key("context"), "hive {args:?}");
    assert!(!result.contains_key("data"), "hive {args:?}");
}

#[test]
fn upgrade_requires_operator_consent_before_install_discovery() {
    let sandbox = Sandbox::new();
    let args = ["upgrade", "--json"];
    let output = sandbox.run(&args);
    assert_json_failure(&output, &args, "upgrade", "INVALID_ARGUMENT", 2);
    assert!(String::from_utf8_lossy(&output.stdout).contains("--use-standard-build"));
    assert!(output.stderr.is_empty());

    let args = ["--agent", "upgrade", "--json", "--use-standard-build"];
    let output = sandbox.run(&args);
    assert_json_failure(&output, &args, "upgrade", "UNAUTHORIZED", 6);
    assert!(output.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn top_level_help_and_version_run_without_a_workspace() {
    let sandbox = Sandbox::new();
    for args in [["--help"].as_slice(), &["--json", "--help"]] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(0), "hive {args:?}");
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains("Usage: hive"), "{help}");
        assert!(help.contains("--workspace"), "{help}");
        for domain in [
            "task",
            "workspace",
            "conversation",
            "backup",
            "project",
            "artifact",
            "resource",
            "label",
            "operation",
        ] {
            assert!(help.contains(&format!("\n  {domain} ")), "{help}");
        }
        for obsolete in [
            "\n  issue ",
            "\n  memory ",
            "--contract",
            "--at ",
            "--authority",
            "--project-root",
        ] {
            assert!(!help.contains(obsolete), "{help}");
        }
        assert!(output.stderr.is_empty(), "hive {args:?}");
    }
    for args in [["--version"].as_slice(), &["--format=json", "--version"]] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(0), "hive {args:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            concat!("hive ", env!("CARGO_PKG_VERSION"))
        );
        assert!(output.stderr.is_empty(), "hive {args:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn explicit_dolt_validation_refuses_ambiguous_selection_without_touching_config() {
    let sandbox = Sandbox::new();
    for args in [
        &["--json", "validate"][..],
        &["--json", "validate", "--all", "--project", PROJECT],
        &[
            "--json",
            "validate",
            "--all",
            "--database",
            "fixture_db",
            "--workspace-id",
            "01900000-0000-7000-8000-000000000001",
            "--port",
            "0",
        ],
    ] {
        let output = sandbox.run(args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
    }

    sandbox.assert_empty();
}

#[test]
fn context_resolve_rejects_parent_options_with_the_requested_envelope() {
    let sandbox = Sandbox::new();
    for args in [
        &["context", "--json", "resolve"][..],
        &["context", "--format=json", "resolve"],
        &["--json", "context", "--workspace=fixture", "resolve"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            serde_json::json!({
                "schema_version": 2,
                "ok": false,
                "command": "context resolve",
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "Supply common options before context or after resolve.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }

    for args in [
        &["context", "--workspace=--json", "resolve"][..],
        &["context", "resolve", "--", "--json"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }

    for args in [
        &["--json", "context", "--workspace=--contract=2", "resolve"][..],
        &["--json", "context", "resolve", "--"],
    ] {
        assert_json_failure(
            &sandbox.run(args),
            args,
            "context resolve",
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn unknown_context_resolve_option_preserves_errors_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let command = ["context", "resolve"];
    for (prefix, options) in [
        (&[][..], &["--unknown", "--json"][..]),
        (&[], &["--unknown", "--json"]),
        (&[], &["--unknown=--contract=1", "--json"]),
        (&[], &["--unknown=--", "--format=json"]),
        (&[], &["--unknown", "--typo", "--json"]),
        (&[], &["-x", "--json"]),
        (&[], &["-xyz", "--unknown", "--format=json"]),
        (
            &[],
            &[
                "-xy=--contract=1",
                "-x",
                "--typo",
                "--typo=--json",
                "--json",
                "--",
            ],
        ),
    ] {
        let args = [prefix, &command, options].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            serde_json::json!({
                "schema_version": 2,
                "ok": false,
                "command": "context resolve",
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "An argument or command is not recognized.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }

    for options in [
        &["--unknown=--json"][..],
        &["--unknown", "--", "--json"],
        &["--", "--unknown", "--json"],
        &["--unknown", "detached", "--json"],
        &["-x", "detached", "--json"],
        &["-xy=--json"],
        &["-x--json"],
        &["-xy", "--workspace=--json"],
        &["-x", "--workspace", "--json"],
        &["-xy", "--typo", "--", "--json"],
    ] {
        let args = [&command[..], options].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }

    sandbox.assert_empty();
}

#[test]
fn context_resolve_unknown_option_recovery_has_a_retry_limit() {
    let sandbox = Sandbox::new();
    let unknown: Vec<_> = (0..33).map(|i| format!("--unknown-{i}")).collect();
    for count in [32, 33] {
        let args: Vec<_> = ["context", "resolve"]
            .into_iter()
            .chain(unknown[..count].iter().map(String::as_str))
            .chain(["--json"])
            .collect();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{count} unknown options");
        if count == 32 {
            assert!(output.stderr.is_empty());
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], "context resolve");
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        } else {
            assert!(output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
        }
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_dolt_port_preserves_the_explicit_contract_and_format() {
    let sandbox = Sandbox::new();
    let target = [
        "validate",
        "--all",
        "--database",
        "fixture_db",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
    ];
    for (prefix, options) in [
        (&["--json"][..], &["--port", "0"][..]),
        (&["--json"], &["--port", "0"]),
        (&[], &["--port", "0", "--json"]),
        (&["--json"], &["--port", "-1"]),
        (&["--json"], &["--port=-1"]),
    ] {
        let args = [prefix, &target, options].concat();
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert_eq!(report["schema_version"], 2, "{args:?} {report}");
        assert_eq!(report["command"], "validate", "{args:?} {report}");
        assert_eq!(
            report["error"]["code"], "INVALID_ARGUMENT",
            "{args:?} {report}"
        );
        assert_eq!(
            report["error"]["message"], "Supply a Dolt port between 1 and 65535.",
            "{args:?} {report}"
        );
        assert!(output.stderr.is_empty(), "{args:?}");
    }

    let args = [&target[..], &["--port=--json"]].concat();
    let output = sandbox.run(&args);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn value_options_preserve_every_occurrence_at_each_command_depth() {
    let sandbox = Sandbox::new();
    let values = [
        ("--workspace", WORKSPACE, "different-workspace-fixture"),
        ("--project", PROJECT, "different-project-fixture"),
    ];
    for &(command, leaf) in READ_COMMANDS {
        for (option, first, second) in values {
            let original = [option, first];
            let repeat = [option, first, option, first, option, first];
            let conflict = [option, first, option, second, option, first];
            for (before, after) in [
                (repeat.as_slice(), [].as_slice()),
                (&[], &repeat),
                (&original, &original),
            ] {
                let args = [&["--json"], before, leaf, after].concat();
                let output = sandbox.run(&args);
                if command == "task show" && option == "--workspace" {
                    let (code, status) = if cfg!(target_os = "linux") {
                        ("NOT_FOUND", 3)
                    } else {
                        ("NOT_IMPLEMENTED", 7)
                    };
                    assert_json_failure(&output, &args, command, code, status);
                } else {
                    assert_json_failure(&output, &args, command, "INVALID_ARGUMENT", 2);
                }
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert!(
                    !report["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("Conflicting")
                );
            }
            for (before, after) in [
                (conflict.as_slice(), [].as_slice()),
                (&[], &conflict),
                (&original, &[option, second]),
            ] {
                let args = [&["--json"], before, leaf, after].concat();
                let output = sandbox.run(&args);
                assert_json_failure(&output, &args, command, "INVALID_ARGUMENT", 2);
                for stream in [&output.stdout, &output.stderr] {
                    let diagnostic = String::from_utf8_lossy(stream);
                    assert!(!diagnostic.contains(first), "hive {args:?}: {diagnostic}");
                    assert!(!diagnostic.contains(second), "hive {args:?}: {diagnostic}");
                }
            }
        }
    }
}

#[test]
fn incompatible_output_options_keep_json_in_both_positions() {
    let sandbox = Sandbox::new();
    let conflicts: &[(&[&str], &[&str])] = &[
        (&["--json", "--format", "text"], &[]),
        (&[], &["--format=text", "--json"]),
        (&["--json"], &["--format=text"]),
        (&["--format", "text"], &["--json"]),
        (&["--format", "text", "--format=json", "--format=text"], &[]),
        (&[], &["--format=text", "--format=json", "--format=text"]),
        (&["--format=json"], &["--format", "text"]),
        (&["--format=text"], &["--format", "json"]),
    ];
    for &(command, leaf) in READ_COMMANDS {
        for &(before, after) in conflicts {
            let args = [before, leaf, after].concat();
            let output = sandbox.run(&args);
            assert_json_failure(&output, &args, command, "INVALID_ARGUMENT", 2);
        }
    }
}

#[test]
fn task_show_validates_explicit_target_and_selector() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000010";

    let help = sandbox.run(&["task", "show", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.contains("Usage: hive task show"), "{help_text}");
    assert!(
        help_text.contains("UUID") && help_text.contains("#"),
        "{help_text}"
    );
    assert!(help_text.contains("--workspace-id"), "{help_text}");
    assert!(help_text.contains("--database"), "{help_text}");
    assert!(help_text.contains("--port"), "{help_text}");
    assert!(help.stderr.is_empty());

    for args in [
        ["--json", "task", "show"].as_slice(),
        &[
            "--json",
            "--project",
            PROJECT,
            "task",
            "show",
            "#1",
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port",
            "3307",
        ],
        &[
            "--json",
            "task",
            "show",
            "#1",
            "--authority",
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port",
            "3307",
        ],
        &[
            "--json",
            "task",
            "show",
            "#1",
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port",
            "0",
        ],
        &[
            "--json",
            "task",
            "show",
            "#1",
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port=-1",
        ],
    ] {
        let output = sandbox.run(args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "task show", "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
    }

    let missing_work_root = ["--json", "task", "show", "#1"];
    let (code, status) = CONFIGURED_SETUP_ERROR;
    assert_json_failure(
        &sandbox.run(&missing_work_root),
        &missing_work_root,
        "task show",
        code,
        status,
    );

    for bad_selector in ["-1", "-1.5"] {
        let args = [
            "task",
            "show",
            bad_selector,
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port",
            "3307",
            "--json",
        ];
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "task show", "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
    }

    for bad_selector in [
        "1",
        "#0",
        "#-1",
        "bad-selector",
        "01900000-0000-7000-8000-00000000000A",
        "01900000-0000-4000-8000-00000000000a",
    ] {
        let args = [
            "--json",
            "task",
            "show",
            bad_selector,
            "--workspace-id",
            uuid,
            "--database",
            "fixture_db",
            "--port",
            "3307",
        ];
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{bad_selector} {report}");
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "task show");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(!report.to_string().contains(bad_selector), "{bad_selector}");
        assert!(output.stderr.is_empty());
    }
    sandbox.assert_empty();
}

#[test]
fn task_queries_preserve_explicit_scopes_and_guide_missing_setup() {
    let sandbox = Sandbox::new();
    let (setup_code, setup_status) = CONFIGURED_SETUP_ERROR;
    for view in ["list", "ready", "blocked"] {
        let command = format!("task {view}");
        let leaf = sandbox.run(&["task", view, "--help"]);
        assert_eq!(leaf.status.code(), Some(0));
        let help = String::from_utf8(leaf.stdout).unwrap();
        assert!(help.contains(&format!("Usage: hive {command}")));
        if view == "ready" {
            assert!(help.contains("#first-ready-task"), "{help}");
        }
        for option in ["--all", "--area", "--project", "--limit", "--cursor"] {
            assert!(help.contains(option), "{help}");
        }

        let missing_target = ["--json", "task", view, "--all"];
        assert_json_failure(
            &sandbox.run(&missing_target),
            &missing_target,
            &command,
            setup_code,
            setup_status,
        );

        let target = [
            "--json",
            "task",
            view,
            "--workspace-id",
            "01900000-0000-7000-8000-000000000001",
            "--database",
            "fixture_db",
            "--port",
            "3307",
        ];
        let uuid = "01900000-0000-7000-8000-00000000000a";
        for (options, code) in [
            ([].as_slice(), (setup_code, setup_status)),
            (&["--area", "root"], ("INVALID_ARGUMENT", 2)),
            (
                &["--area", "01900000-0000-7000-8000-00000000000A"],
                ("INVALID_ARGUMENT", 2),
            ),
            (&["--project", "project-slug"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--area", uuid], ("AMBIGUOUS_SCOPE", 2)),
            (&["--area", uuid, "--project", uuid], ("AMBIGUOUS_SCOPE", 2)),
            (&["--all", "--project", uuid], ("AMBIGUOUS_SCOPE", 2)),
            (&["--all", "--limit", "0"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--limit", "101"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--status", "TODO"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--type", "Task"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--priority", "-1"], ("INVALID_ARGUMENT", 2)),
            (&["--all", "--project-root", "."], ("INVALID_ARGUMENT", 2)),
        ] {
            let args: Vec<_> = target.iter().chain(options).copied().collect();
            let output = sandbox.run(&args);
            assert_json_failure(&output, &args, &command, code.0, code.1);
        }
    }
}

#[test]
fn task_queries_recover_only_actual_output_options_after_unknown_flags() {
    let sandbox = Sandbox::new();
    for view in ["list", "ready", "blocked"] {
        let command = format!("task {view}");
        for options in [
            &["--json", "--all", "--bogus"][..],
            &["--all", "--bogus", "--json"],
            &["--all", "--bogus", "--format", "json"],
        ] {
            let args = [&["task", view][..], options].concat();
            let output = sandbox.run(&args);
            assert_json_failure(&output, &args, &command, "INVALID_ARGUMENT", 2);
            assert!(output.stderr.is_empty(), "{args:?}");
        }

        let args = ["task", view, "--all", "--bogus=--json"];
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_dolt_list_project_preserves_late_and_json_options() {
    let sandbox = Sandbox::new();
    let target = [
        "task",
        "list",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let malformed = "01900000-0000-7000-8000-00000000000A";
    let selection = ["--project", malformed, "--json"];
    for args in [
        [target.as_slice(), &selection].concat(),
        [selection.as_slice(), &target].concat(),
    ] {
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "task list", "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .contains("UUIDv7")
        );
        assert!(!report.to_string().contains(malformed));
        assert!(output.stderr.is_empty(), "{args:?}");
    }

    let args = [target.as_slice(), &["--project=--json"]].concat();
    let output = sandbox.run(&args);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8(output.stderr).unwrap().contains("UUIDv7"));
}

#[cfg(target_os = "linux")]
#[test]
fn configured_early_errors_use_cli_and_global_output_preferences() {
    let sandbox = Sandbox::new();
    let global = sandbox.0.join("hive/config.yml");
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(&global, "version: 1\noutput:\n  format: json\n").unwrap();
    let endpoint = ["task", "list", "--port", "synthetic-invalid-port"];
    let artifact = ["artifact", "list", "--limit", "0"];
    for (args, command) in [(&endpoint, "task list"), (&artifact, "artifact list")] {
        let output = sandbox.run(args);
        assert!(output.stderr.is_empty());
        assert_json_failure(&output, args, command, "INVALID_ARGUMENT", 2);
        assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-invalid-port"));
    }

    fs::write(&global, "version: 1\noutput:\n  format: text\n").unwrap();
    let text = sandbox.run(&endpoint);
    assert_eq!(text.status.code(), Some(2));
    assert!(text.stdout.is_empty());
    assert!(String::from_utf8_lossy(&text.stderr).contains("port"));

    fs::write(&global, "version: 1\noutput:\n  format: json\n").unwrap();
    let selector = ["task", "show", "synthetic-invalid-selector"];
    assert_json_failure(
        &sandbox.run(&selector),
        &selector,
        "task show",
        "INVALID_ARGUMENT",
        2,
    );

    fs::write(&global, "version: 1\nunknown: true\n").unwrap();
    let explicit = [&endpoint[..], &["--json"]].concat();
    assert_json_failure(
        &sandbox.run(&explicit),
        &explicit,
        "task list",
        "INVALID_ARGUMENT",
        2,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn dedicated_parsers_preserve_work_root_at_root_and_leaf() {
    let sandbox = Sandbox::new();
    let options = ["--work-root", sandbox.0.to_str().unwrap(), "--json"];
    let id = "01900000-0000-7000-8000-000000000001";
    for command in [
        &["project", "list"][..],
        &[
            "project",
            "create",
            "--name",
            "Synthetic",
            "--actor",
            "fixture",
            "--request-id",
            id,
            "--evidence-file",
            FILE,
        ],
        &["artifact", "list"],
        &["conversation", "list", "--bot", id],
    ] {
        let name = command[..2].join(" ");
        for args in [
            [&options[..], command].concat(),
            [command, &options].concat(),
        ] {
            let output = sandbox.run(&args);
            assert_json_failure(&output, &args, &name, "INVALID_CONFIG", 2);
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                report["error"]["input"],
                serde_json::json!({"kind": "work_root", "source": "cli"}),
                "{args:?}"
            );
        }
    }
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[test]
fn configured_diagnostics_identify_invalid_ancestor_settings() {
    let sandbox = Sandbox::new();
    let root = sandbox.0.join("work root's");
    let child = root.join("child");
    let settings = root.join(".local/hive");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(&settings).unwrap();
    fs::write(
        settings.join("hive.yml"),
        "version: synthetic-private-value\n",
    )
    .unwrap();

    let args = ["--json", "task", "list"];
    let output = sandbox.run_from(&child, &args);
    assert_json_failure(&output, &args, "task list", "INVALID_CONFIG", 2);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["error"]["input"]["source"], "ancestor");
    let message = report["error"]["message"].as_str().unwrap();
    let quoted_root = root.to_str().unwrap().replace('\'', "'\\''");
    assert!(message.contains(&format!("--work-root '{quoted_root}'")));
    assert!(!message.contains("/child"));
    assert!(!message.contains("synthetic-private-value"));
    assert!(output.stderr.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn configured_inspection_preserves_workspace_selection_source() {
    let sandbox = Sandbox::new();
    let root = sandbox.0.join("work");
    let child = root.join("nested");
    let config = root.join(".local/hive");
    let workspace = sandbox.0.join("workspace");
    let id = "01900000-0000-7000-8000-000000000001";
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::create_dir(&workspace).unwrap();
    fs::write(
        workspace.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {id}\nschema_version: 1\npolicy_revision: \"{REVISION}\"\n"
        ),
    )
    .unwrap();
    fs::write(
        config.join("hive.yml"),
        format!(
            "version: 1\nwork_root: {}\nworkspace: {}\nworkspace_id: {id}\narea_id: {id}\nproject_id: {id}\n",
            serde_json::json!(root),
            serde_json::json!(workspace),
        ),
    )
    .unwrap();

    let workspace = workspace.to_str().unwrap();
    for (source, flags, override_text) in [
        ("work-root", &[][..], String::new()),
        (
            "cli",
            &["--workspace", workspace][..],
            format!(" --workspace '{workspace}'"),
        ),
    ] {
        let args = [&["--json", "task", "list"][..], flags].concat();
        let output = sandbox.run_from(&child, &args);
        assert_json_failure(&output, &args, "task list", "AUTHORITY_UNVERIFIED", 7);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let message = report["error"]["message"].as_str().unwrap();
        assert!(message.contains(&format!("'{workspace}' (source {source})")));
        assert!(message.contains(&format!(
            "hive config show --scope work-root --work-root '{}'{} --json.",
            root.display(),
            override_text,
        )));
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn malformed_dolt_config_scope_preserves_late_and_json_options() {
    let sandbox = Sandbox::new();
    let command = ["config", "show"];
    let assert_scope_error = |args: &[&str], flag: &str| {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["ok"], false, "{args:?}");
        assert_eq!(report["command"], "config show", "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
        let message = report["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(flag) && message.contains("UUIDv7"),
            "{args:?}"
        );
    };
    for (flag, value) in [
        ("--area", "-1"),
        ("--area", "123"),
        ("--project", "-1"),
        ("--project", "01900000-0000-7000-8000-00000000000A"),
    ] {
        let args = [command.as_slice(), &[flag, value, "--json"]].concat();
        assert_scope_error(&args, flag);
    }

    for (flag, json_literal, contract_literal) in [
        ("--area", "--area=--json", "--area=--contract"),
        ("--project", "--project=--json", "--project=--contract"),
    ] {
        let args = [command.as_slice(), &[json_literal]].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("UUIDv7"), "{args:?}");
        assert!(!stderr.contains("--json"), "{args:?}");

        let args = [command.as_slice(), &[contract_literal, "--json"]].concat();
        assert_scope_error(&args, flag);
    }
}

#[test]
fn bot_metadata_requires_a_target_and_exact_show_id() {
    let sandbox = Sandbox::new();
    for (command, args) in [
        ("bot list", &["bot", "list", "--status", "retired"][..]),
        (
            "bot show",
            &["bot", "show", BOT, "--database", "fixture_db"],
        ),
    ] {
        let mut flags = vec!["--json"];
        flags.extend(args);
        let (code, status) = if command == "bot show" && cfg!(target_os = "linux") {
            ("INVALID_ARGUMENT", 2)
        } else {
            CONFIGURED_SETUP_ERROR
        };
        assert_json_failure(&sandbox.run(&flags), &flags, command, code, status);
    }

    let target = [
        "--database",
        "fixture_db",
        "--port",
        "3307",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
    ];
    for (args, explicit_target) in [
        (&["list"][..], false),
        (&["list", "--status", "Active"], true),
        (&["list", "--limit", "0"], true),
        (&["list", "--limit", "101"], true),
        (&["list", "--after", "legacy-key"], true),
        (&["list", "--workspace", "fixture"], true),
        (&["list", "--project", "project-fixture"], true),
        (&["list", "--at", REVISION], true),
        (&["list", "--authority"], true),
        (&["show", BOT], true),
        (&["show", "01900000-0000-4000-8000-00000000000a"], true),
        (&["show", "01900000-0000-7000-8000-00000000000A"], true),
    ] {
        let mut flags = vec!["--json", "bot"];
        flags.extend(args);
        if explicit_target {
            flags.extend(target);
        }
        let output = sandbox.run(&flags);
        let (code, status) = if !explicit_target {
            CONFIGURED_SETUP_ERROR
        } else if args.contains(&"--workspace") {
            if cfg!(target_os = "linux") {
                ("NOT_FOUND", 3)
            } else {
                ("NOT_IMPLEMENTED", 7)
            }
        } else {
            ("INVALID_ARGUMENT", 2)
        };
        assert!(output.stderr.is_empty());
        assert_json_failure(&output, &flags, &format!("bot {}", args[0]), code, status);
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_dolt_bot_arguments_preserve_trailing_contract_and_format() {
    let sandbox = Sandbox::new();
    let target = [
        "--database",
        "fixture_db",
        "--port",
        "3307",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
    ];
    let check = |args: &[&str], leaf: &str, code, exit| {
        let output = sandbox.run(args);
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}\n{output:?}"));
        assert_eq!(output.status.code(), Some(exit), "{args:?}: {report}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], format!("bot {leaf}"));
        assert_eq!(report["error"]["code"], code);
        assert!(report.get("context").is_none(), "{args:?}");
        report
    };
    for (options, code, exit) in [
        (
            &["show", "01900000-0000-7000-8000-00000000000A"][..],
            "INVALID_ARGUMENT",
            2,
        ),
        (&["list", "--limit", "malformed"], "INVALID_ARGUMENT", 2),
        (&["list", "--limit", "-1"], "INVALID_ARGUMENT", 2),
        (&["list", "--limit=-1"], "INVALID_ARGUMENT", 2),
        (&["list", "--limit", "101"], "INVALID_ARGUMENT", 2),
        (&["list", "--limit"], "INVALID_ARGUMENT", 2),
        (
            &["list", "--project", "INVALID_PROJECT"],
            "INVALID_ARGUMENT",
            2,
        ),
        (&["list", "--cursor", "malformed"], "STALE_CURSOR", 5),
        (&["list", "--cursor"], "INVALID_ARGUMENT", 2),
        (&["list", "--cursor", "-1"], "INVALID_ARGUMENT", 2),
        (&["list", "--cursor=-1"], "STALE_CURSOR", 5),
        (&["list", "--status", "-1"], "INVALID_ARGUMENT", 2),
        (&["list", "--status=-1"], "INVALID_ARGUMENT", 2),
    ] {
        let (leaf, options) = options.split_first().unwrap();
        let args = [&["bot", leaf][..], &target, options, &["--json"]].concat();
        check(&args, leaf, code, exit);
    }

    let report = check(
        &[
            "bot",
            "show",
            "01900000-0000-7000-8000-00000000000a",
            "--asset-commit",
            REVISION,
            "--asset-commit",
            REVISION,
            "--json",
        ],
        "show",
        "INVALID_ARGUMENT",
        2,
    );
    assert_eq!(report["error"]["message"], "Arguments conflict.");

    let command = ["bot", "list"];
    let trailing = ["--json"];
    for (flag, value) in [
        ("--database", "fixture_db"),
        ("--workspace-id", "01900000-0000-7000-8000-000000000001"),
        ("--port", "3307"),
        ("--status", "active"),
        ("--cursor", "cursor-fixture"),
        ("--limit", "25"),
    ] {
        let other = target
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pair| pair[0] != flag)
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        for invalid in [&[flag][..], &[flag, "-1"]] {
            let args = [&command[..], &other, invalid, &trailing].concat();
            check(&args, "list", "INVALID_ARGUMENT", 2);
        }
        let duplicate = [flag, value, flag, value];
        let args = [&command[..], &other, &duplicate, &trailing].concat();
        let report = check(&args, "list", "INVALID_ARGUMENT", 2);
        assert_eq!(
            report["error"]["message"], "Arguments conflict.",
            "{args:?}"
        );
    }

    for flag in ["--project", "--workspace"] {
        let empty = format!("{flag}=");
        for invalid in [&[flag][..], &[flag, "-1"], &[empty.as_str()]] {
            let root = [invalid, &trailing, &command, &target].concat();
            let leaf = [&command[..], &target, invalid, &trailing].concat();
            check(&root, "list", "INVALID_ARGUMENT", 2);
            check(&leaf, "list", "INVALID_ARGUMENT", 2);
        }
    }

    for (literal, exit) in [
        ("--project=--json", 2),
        ("--cursor=--json", 5),
        ("--status=--json", 2),
        ("--database=--json", 2),
        ("--workspace-id=--json", 2),
    ] {
        let command = ["bot", "list"];
        let trailing = [];
        let args = [&command[..], &target, &[literal], &trailing].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(exit), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
        if literal == "--project=--json" {
            let args = [&[literal][..], &command, &target, &trailing].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(exit), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert!(!output.stderr.is_empty(), "{args:?}");
        }
    }
    sandbox.assert_empty();
}

#[test]
fn area_reads_preserve_scope_and_help() {
    let sandbox = Sandbox::new();
    let list_help = sandbox.run(&["area", "list", "--help"]);
    assert_eq!(list_help.status.code(), Some(0));
    let help = String::from_utf8(list_help.stdout).unwrap();
    for option in ["--parent", "--limit", "--cursor", "--workspace-id"] {
        assert!(help.contains(option), "{help}");
    }
    let tree_help = sandbox.run(&["area", "tree", "--help"]);
    assert_eq!(tree_help.status.code(), Some(0));
    assert!(
        String::from_utf8(tree_help.stdout)
            .unwrap()
            .contains("--root")
    );
    let target = [
        "--json",
        "area",
        "list",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    for options in [
        &["--project", "fixture"][..],
        &["--parent", "unsafe'path/fixture"][..],
        &["--limit", "0"][..],
        &["--limit", "101"][..],
    ] {
        let args: Vec<_> = target.into_iter().chain(options.iter().copied()).collect();
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{report}");
        assert!(output.stderr.is_empty());
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "area list");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(!report.to_string().contains("unsafe'path/fixture"));
    }
    sandbox.assert_empty();
}

#[test]
fn configured_catalog_reads_require_setup_and_preserve_explicit_selectors() {
    let sandbox = Sandbox::new();
    for command in [
        ["project", "show"],
        ["area", "show"],
        ["area", "list"],
        ["area", "tree"],
        ["resource", "list"],
        ["label", "list"],
    ] {
        let (code, status) = CONFIGURED_SETUP_ERROR;
        let args = [command.as_slice(), &["--json"]].concat();
        let name = command.join(" ");
        assert_json_failure(&sandbox.run(&args), &args, &name, code, status);

        if matches!(command[1], "list" | "tree") && command[0] == "area" {
            continue;
        }
        let explicit = [
            args.as_slice(),
            &[
                "--workspace-id",
                "01900000-0000-7000-8000-000000000001",
                "--database",
                "db",
                "--port",
                "3307",
            ],
        ]
        .concat();
        assert_json_failure(
            &sandbox.run(&explicit),
            &explicit,
            &name,
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn explicit_area_show_reports_missing_id_before_common_option_errors() {
    let sandbox = Sandbox::new();
    let command = [
        "area",
        "show",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
        "--database",
        "db",
        "--port",
        "0",
    ];
    for (root, leaf) in [
        (&[][..], &["--project", "valid-slug", "--json"][..]),
        (&["--json", "--project", "first"], &["--project", "second"]),
        (&["--format", "text"], &["--json"]),
    ] {
        let args = [root, command.as_slice(), leaf].concat();
        let output = sandbox.run(&args);
        assert_json_failure(&output, &args, "area show", "INVALID_ARGUMENT", 2);
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report["error"]["message"],
            "A required argument or command is missing."
        );
    }

    let args = [command.as_slice(), &["--project", "valid-slug"]].concat();
    let output = sandbox.run(&args);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error: A required argument or command is missing.\n\nUsage: hive area show [OPTIONS] <ID>\n"
    );
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[test]
fn configured_other_workspace_errors_name_each_command_selector() {
    let sandbox = Sandbox::new();
    let root = sandbox.0.join("work");
    let config = root.join(".local/hive");
    let saved = sandbox.0.join("saved");
    let other = sandbox.0.join("other");
    let id = "01900000-0000-7000-8000-000000000001";
    let other_id = "01900000-0000-7000-8000-000000000002";
    fs::create_dir_all(&config).unwrap();
    for (path, workspace_id) in [(&saved, id), (&other, other_id)] {
        fs::create_dir(path).unwrap();
        fs::write(
            path.join("hive-workspace.yml"),
            format!("version: 2\nworkspace_id: {workspace_id}\nschema_version: 1\npolicy_revision: \"{REVISION}\"\n"),
        ).unwrap();
    }
    fs::write(
        config.join("hive.yml"),
        format!(
            "version: 1\nwork_root: {}\nworkspace: {}\nworkspace_id: {id}\narea_id: {id}\nproject_id: {id}\n",
            serde_json::json!(root),
            serde_json::json!(saved)
        ),
    ).unwrap();
    for (command, selector, kind) in [
        (
            ["project", "show"],
            "the positional Project ID in project show PROJECT-ID",
            "project",
        ),
        (
            ["area", "show"],
            "the positional Area ID in area show ID",
            "area",
        ),
        (["resource", "list"], "--area", "area"),
        (["label", "list"], "--project", "project"),
    ] {
        let args = [
            command.as_slice(),
            &["--workspace", other.to_str().unwrap(), "--json"],
        ]
        .concat();
        let output = sandbox.run_from(&root, &args);
        assert_json_failure(&output, &args, &command.join(" "), "INVALID_ARGUMENT", 2);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Supply {selector} "))
        );
        assert_eq!(
            report["error"]["input"],
            serde_json::json!({ "kind": kind, "source": "cli" })
        );
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn unknown_area_create_options_keep_the_late_envelope() {
    let sandbox = Sandbox::new();
    for unknown in [
        &["--unknown=--contract=1"][..],
        &["--unknown", "fixture-value"],
        &["--unknown"],
    ] {
        let args = [&["area", "create"][..], unknown, &["--json"]].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "schema_version": 2, "ok": false, "command": "area create",
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "An argument or command is not recognized.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }
    let literal = sandbox.run(&["area", "create", "--unknown=--json"]);
    assert_eq!(literal.status.code(), Some(2));
    assert!(literal.stdout.is_empty());
    assert!(!literal.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn malformed_area_create_values_and_conflicts_keep_the_envelope() {
    let sandbox = Sandbox::new();
    let command = [
        "area",
        "create",
        "--slug",
        "fixture",
        "--name",
        "Fixture",
        "--actor",
        "fixture",
        "--request-id",
        "01900000-0000-7000-8000-000000000003",
        "--evidence-file",
        "fixture.json",
        "--workspace",
        ".",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
        "--database",
        "fixture",
        "--port",
        "3307",
    ];
    let flags = ["--json"];
    for invalid in [
        &["--project", "BAD!"][..],
        &["--slug", "duplicate-slug"],
        &["unexpected-position"],
    ] {
        for args in [
            [&flags[..], &command, invalid].concat(),
            [&command[..], invalid, &flags].concat(),
        ] {
            let result = sandbox.run(&args);
            assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
            assert!(result.stderr.is_empty(), "{args:?}: {result:?}");
            let report: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], "area create");
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
            assert!(!report.to_string().contains("BAD!"));
            assert!(!report.to_string().contains("duplicate-slug"));
        }
    }
    let args = [&command[..], &["--project", "BAD!", "--name=--json"]].concat();
    let result = sandbox.run(&args);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert!(!result.stderr.is_empty());
    let before_end = [&command[..], &["unexpected-position", "--", "--json"]].concat();
    let result = sandbox.run(&before_end);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());

    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let mut invalid: Vec<_> = command.iter().map(OsString::from).collect();
        let name = command.iter().position(|arg| *arg == "--name").unwrap();
        invalid[name + 1] = OsString::from_vec(vec![255]);
        invalid.extend(flags.into_iter().map(OsString::from));
        let output = sandbox.run(&invalid);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "area create");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_dolt_area_options_preserve_json_at_root_and_leaf() {
    let sandbox = Sandbox::new();
    let target = [
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let selectors = ["--json"];
    let project = ["--project", "BAD!"];
    let cursor = ["--cursor", "-1"];
    let root = ["--root", "-1"];
    let cases = [
        ("area list", &["area", "list"][..], &cursor[..], false),
        ("area list", &["area", "list"][..], &project[..], false),
        ("area list", &["area", "list"][..], &project[..], true),
        ("area tree", &["area", "tree"][..], &root[..], false),
        ("area tree", &["area", "tree"][..], &project[..], false),
        ("area tree", &["area", "tree"][..], &project[..], true),
        (
            "area show",
            &["area", "show", target[1]][..],
            &project[..],
            false,
        ),
        (
            "area show",
            &["area", "show", target[1]][..],
            &project[..],
            true,
        ),
    ];
    for (name, command, invalid, at_root) in cases {
        let command = [command, &target].concat();
        let invalid_command = if at_root {
            [invalid, &command].concat()
        } else {
            [&command[..], invalid].concat()
        };
        let early = [&selectors[..], &invalid_command].concat();
        let late = [&invalid_command[..], &selectors].concat();
        let output = sandbox.run(&early);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{early:?}");
        assert_eq!(report["schema_version"], 2, "{early:?}");
        assert_eq!(report["command"], name, "{early:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{early:?}");
        assert!(!report.to_string().contains(invalid[1]), "{early:?}");
        assert!(output.stderr.is_empty(), "{early:?}");

        let trailing = sandbox.run(&late);
        assert_eq!(trailing.status.code(), output.status.code(), "{late:?}");
        assert_eq!(trailing.stdout, output.stdout, "{late:?}");
        assert!(trailing.stderr.is_empty(), "{late:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn dolt_resource_reads_preserve_json_errors_and_option_literals() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    let target = [
        "--workspace-id",
        id,
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let selectors = ["--json"];
    let help = sandbox.run(&["resource", "show", "--help"]);
    assert!(help.status.success(), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("hive resource show"));
    for (command, invalid, at_root, code) in [
        (
            &["list", "--all"][..],
            &["--project", "BAD!"][..],
            true,
            "INVALID_ARGUMENT",
        ),
        (
            &["list", "--all"][..],
            &["--cursor", "-1"][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (
            &["list", "--all"][..],
            &["--limit", "-1"][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (
            &["list", "--all"][..],
            &["--workspace", "-1"][..],
            true,
            "INVALID_ARGUMENT",
        ),
        (
            &["list", "--all"][..],
            &["--all"][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (
            &["list"][..],
            &["--all=false"][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (
            &["show", id][..],
            &["--area", id][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (
            &["list", "--all"][..],
            &["--task", id][..],
            false,
            "AMBIGUOUS_SCOPE",
        ),
        (&["list"][..], &[][..], false, "INVALID_ARGUMENT"),
        (
            &["list", "--task", "#1"][..],
            &[][..],
            false,
            "INVALID_ARGUMENT",
        ),
        (&["show", "BAD!"][..], &[][..], false, "INVALID_ARGUMENT"),
    ] {
        let name = format!("resource {}", command[0]);
        let command = [&["resource"][..], command, &target].concat();
        let invalid_command = if at_root {
            [invalid, &command].concat()
        } else {
            [&command[..], invalid].concat()
        };
        let early = sandbox.run(&[&selectors[..], &invalid_command].concat());
        let late = sandbox.run(&[&invalid_command[..], &selectors].concat());
        let report: Value = serde_json::from_slice(&early.stdout)
            .unwrap_or_else(|error| panic!("{invalid_command:?}: {error}: {early:?}"));
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], name);
        assert_eq!(report["error"]["code"], code);
        assert!(!report.to_string().contains("BAD!"));
        assert!(early.stderr.is_empty());
        assert_eq!(late.status, early.status, "{invalid_command:?}");
        assert_eq!(late.stdout, early.stdout, "{invalid_command:?}: {late:?}");
        assert!(late.stderr.is_empty());
    }

    for args in [
        &["--project=--json", "resource", "list"][..],
        &["resource", "list", "--cursor=--json", "--at", "BAD!"],
        &["resource", "show", "--", "--json"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }

    sandbox.assert_empty();
}

#[test]
fn malformed_resource_json_switch_preserves_independent_output_selection() {
    let sandbox = Sandbox::new();
    let command = ["resource", "list"];
    let early = sandbox.run(&[&command[..], &["--format", "json", "--json=false"]].concat());
    assert_eq!(early.status.code(), Some(2), "{early:?}");
    assert!(early.stderr.is_empty(), "{early:?}");
    let report: Value = serde_json::from_slice(&early.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["command"], "resource list");
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(
        report["error"]["message"],
        "An argument has a missing or invalid value."
    );

    for options in [
        &["--json=false", "--format", "json"][..],
        &["--json=false", "--json"],
        &["--json", "--json=false"],
    ] {
        let output = sandbox.run(&[&command[..], options].concat());
        assert_eq!(output.status, early.status, "{options:?}");
        assert_eq!(output.stdout, early.stdout, "{options:?}");
        assert!(output.stderr.is_empty(), "{options:?}");
    }

    for args in [
        [&command[..], &["--json=false"]].concat(),
        [&command[..], &["--json=true"]].concat(),
        [&command[..], &["--json="]].concat(),
        [&command[..], &["--json=--json"]].concat(),
        [&command[..], &["--json=--format=json"]].concat(),
        [&command[..], &["--json=false", "--cursor=--json"]].concat(),
        vec!["resource", "show", "--json=false", "--", "--json"],
    ] {
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Usage: hive resource"),
            "{args:?}"
        );
    }
    sandbox.assert_empty();
}

#[test]
fn area_option_recovery_preserves_literals() {
    let sandbox = Sandbox::new();
    for args in [
        &["--project=--json", "area", "list"][..],
        &["area", "list", "--cursor=--json", "--project", "BAD!"],
        &[
            "area",
            "show",
            "--project=--json",
            "01900000-0000-7000-8000-000000000001",
        ],
        &[
            "area",
            "show",
            "--workspace-id",
            "01900000-0000-7000-8000-000000000001",
            "--database",
            "fixture_db",
            "--port",
            "3307",
            "--",
            "--json",
        ],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }

    for invalid in [
        &["--project=--contract", "area", "list"][..],
        &["area", "list", "--project=--contract"],
        &["area", "list", "--cursor", "-1"],
    ] {
        let default = ["--json"]
            .iter()
            .chain(invalid)
            .copied()
            .collect::<Vec<_>>();
        let output = sandbox.run(&default);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{default:?}");
        assert_eq!(report["schema_version"], 2, "{default:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{default:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn directive_help_and_late_json_errors_cover_current_options() {
    let sandbox = Sandbox::new();
    for operation in ["list", "show"] {
        let help = sandbox.run(&["directive", operation, "--help"]);
        assert!(help.status.success());
        let help = String::from_utf8(help.stdout).unwrap();
        for option in [
            "--workspace-scope",
            "--area",
            "--workspace-id",
            "--database",
            "--port",
        ] {
            assert!(help.contains(option), "{help}");
        }
    }
    for args in [
        vec!["directive", "list", "--status", "ACTIVE"],
        vec!["directive", "list", "--project", "BAD_SCOPE"],
        vec!["directive", "list", "--limit", "-1"],
        vec![
            "directive",
            "list",
            "--workspace-scope",
            "--area",
            "malformed",
        ],
        vec![
            "directive",
            "list",
            "--database",
            "first",
            "--database",
            "second",
        ],
        vec!["directive", "list", "--limit"],
        vec!["directive", "list", "--workspace-scope=false"],
        vec!["directive", "list", "--workspace-scope"],
        vec!["directive", "show", "BAD_ID"],
        vec!["directive", "show", "--workspace-scope"],
    ] {
        let mut command = args.clone();
        command.extend(["--json"]);
        let output = sandbox.run(&command);
        let (code, status) = match args.as_slice() {
            ["directive", "list", "--workspace-scope"] => CONFIGURED_SETUP_ERROR,
            [_, "list", "--workspace-scope", "--area", _] if cfg!(target_os = "linux") => {
                ("AMBIGUOUS_SCOPE", 2)
            }
            [_, "list", "--workspace-scope", "--area", _] if !cfg!(target_os = "linux") => {
                ("NOT_IMPLEMENTED", 7)
            }
            _ => ("INVALID_ARGUMENT", 2),
        };
        assert_eq!(output.status.code(), Some(status), "{command:?} {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["schema_version"], 2);
        assert_eq!(value["command"], format!("directive {}", args[1]));
        assert_eq!(value["error"]["code"], code, "{command:?}");
    }

    for args in [
        &["directive", "show", "--", "--json"][..],
        &["directive", "list", "--status=--json"],
        &["directive", "list", "--limit=--json"],
        &["directive", "list", "--project=--json"],
        &["directive", "list", "--workspace-scope=--json"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn unknown_directive_long_option_preserves_errors_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let directive = "01900000-0000-7000-8000-000000000004";
    for leaf in ["list", "show"] {
        let mut command = vec!["directive", leaf];
        if leaf == "show" {
            command.push(directive);
        }
        for options in [
            &["--unknown", "--json"][..],
            &["--unknown=--contract=1", "--format=json"],
            &["--unknown=--help", "--json"],
            &["--unknown=--json", "--format=json"],
        ] {
            let args = [&command[..], options].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stderr.is_empty(), "{args:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                report,
                serde_json::json!({
                    "schema_version": 2, "ok": false, "command": format!("directive {leaf}"),
                    "error": {
                        "code": "INVALID_ARGUMENT",
                        "message": "An argument or command is not recognized.",
                    },
                    "warnings": [],
                }),
                "{args:?}",
            );
        }

        for options in [
            &["--unknown=--json"][..],
            &["--unknown", "--", "--json"],
            &["--", "--unknown", "--json"],
            &["--unknown", "detached", "--json"],
        ] {
            let args = [&command[..], options].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert!(!output.stderr.is_empty(), "{args:?}");
        }
    }
    let args = ["directive", "show", "--unknown", "--json"];
    let output = sandbox.run(&args);
    assert_eq!(output.status.code(), Some(2), "{args:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["command"], "directive show");
    assert_eq!(
        report["error"]["message"],
        "An argument or command is not recognized.",
    );

    let args = ["--json", "directive", "list", "--unknown=--contract=2"];
    let output = sandbox.run(&args);
    assert_json_failure(&output, &args, "directive list", "INVALID_ARGUMENT", 2);
    sandbox.assert_empty();
}

#[test]
fn artifact_help_and_error_boundaries_use_committed_records() {
    let sandbox = Sandbox::new();
    let v2 = sandbox.run(&["artifact", "list", "--help"]);
    assert!(v2.status.success());
    assert!(String::from_utf8(v2.stdout).unwrap().contains("--scope"));
    let create = sandbox.run(&["artifact", "create", "--help"]);
    assert!(create.status.success());
    let help = String::from_utf8(create.stdout).unwrap();
    assert!(help.contains("--if-match") && help.contains("--evidence-file"));
    for (leaf, options) in [
        ("list", &["--limit", "-7"][..]),
        ("list", &["--scope", "unknown:bad"][..]),
        ("list", &["--scope", "one", "--scope", "two"][..]),
        ("list", &["--scope"][..]),
        ("show", &["--workspace", "fixture"][..]),
        ("show", &["not-a-uuid", "--file", "fixture"][..]),
        ("create", &["--kind", "report"][..]),
        ("create", &["--scope", "area:fixture"][..]),
    ] {
        let selectors = ["--json"];
        let command = [&["artifact", leaf][..], options].concat();
        let early = sandbox.run(&[&selectors[..], &command].concat());
        let late = sandbox.run(&[&command[..], &selectors].concat());
        assert_eq!(early.status.code(), Some(2), "{command:?}");
        assert_eq!(early.status.code(), late.status.code(), "{command:?}");
        assert_eq!(early.stdout, late.stdout, "{command:?}");
        assert!(
            early.stderr.is_empty() && late.stderr.is_empty(),
            "{command:?}"
        );
        let report: Value = serde_json::from_slice(&early.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], format!("artifact {leaf}"));
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }

    for args in [
        &["artifact", "list", "--scope=--json"][..],
        &["artifact", "show", "--project=--json"][..],
        &["artifact", "show", "--", "--json"][..],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
    sandbox.assert_empty();
}

#[test]
fn unknown_artifact_long_option_preserves_errors_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let artifact = "01900000-0000-7000-8000-000000000004";
    for leaf in ["list", "show"] {
        let mut command = vec!["artifact", leaf];
        if leaf == "show" {
            command.push(artifact);
        }
        for options in [
            &["--unknown", "--json"][..],
            &["--unknown=--contract=1", "--format=json"],
            &["--unknown=--help", "--json"],
            &["--unknown=--json", "--format=json"],
        ] {
            let args = [&command[..], options].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stderr.is_empty(), "{args:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                report,
                serde_json::json!({
                    "schema_version": 2, "ok": false, "command": format!("artifact {leaf}"),
                    "error": {
                        "code": "INVALID_ARGUMENT",
                        "message": "An argument or command is not recognized.",
                    },
                    "warnings": [],
                }),
                "{args:?}",
            );
        }
        for options in [
            &["--unknown=--json"][..],
            &["--unknown", "--", "--json"],
            &["--", "--unknown", "--json"],
            &["--unknown", "detached", "--json"],
        ] {
            let args = [&command[..], options].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert!(!output.stderr.is_empty(), "{args:?}");
        }

        let args = [&["--json"][..], &command, &["--unknown=--contract=2"]].concat();
        let output = sandbox.run(&args);
        assert_json_failure(
            &output,
            &args,
            &format!("artifact {leaf}"),
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn project_reads_parse_late_flags_and_preserve_literal_values() {
    let sandbox = Sandbox::new();
    let target = [
        "--database",
        "fixture_db",
        "--port",
        "3307",
        "--workspace-id",
        "01900000-0000-7000-8000-000000000001",
    ];
    for (index, (action, options)) in [
        ("list", &["--status", "ACTIVE"][..]),
        ("list", &["--status"]),
        ("list", &["--status=--json"]),
        ("list", &["--limit", "-1"]),
        ("list", &["--limit", "101"]),
        ("show", &["project/fixture"]),
        ("show", &["-1"]),
        ("show", &[]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut args = vec!["project", action];
        args.extend(target);
        args.extend(options);
        args.extend([if index % 2 == 0 {
            "--json"
        } else {
            "--format=json"
        }]);
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], format!("project {action}"), "{args:?}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{args:?}");
        assert!(report.get("context").is_none(), "{args:?}");
    }

    for options in [&["list", "--status=--json"][..], &["show", "--", "--json"]] {
        let mut args = vec![];
        args.push("project");
        args.push(options[0]);
        args.extend(target);
        args.extend_from_slice(&options[1..]);
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    let output = sandbox.run(&["project", "list", "--help"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("--status"));
    assert!(output.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn unknown_project_long_option_keeps_original_error_with_late_json() {
    let sandbox = Sandbox::new();
    for (command, args) in [
        (
            "project list",
            &["project", "list", "--unknown", "--json"][..],
        ),
        (
            "project list",
            &["project", "list", "--unknown", "--limit", "0", "--json"],
        ),
        (
            "project list",
            &["project", "list", "--unknown=--contract=1", "--json"],
        ),
        (
            "project list",
            &["project", "list", "--unknown=--help", "--json"],
        ),
        (
            "project show",
            &[
                "project",
                "show",
                "--unknown=--json",
                "01900000-0000-7000-8000-000000000003",
                "--format=json",
            ],
        ),
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "schema_version": 2, "ok": false, "command": command,
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "An argument or command is not recognized.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_dependency_options_keep_the_late_envelope() {
    let sandbox = Sandbox::new();
    let task = "01900000-0000-7000-8000-000000000003";
    let prerequisite = "01900000-0000-7000-8000-000000000004";
    for (action, unknown) in [
        ("add-dependency", &["--unknown=--contract=1"][..]),
        ("remove-dependency", &["--unknown", "fixture-value"]),
        ("add-dependency", &["unexpected-position"]),
    ] {
        let args = [
            &["task", action][..],
            unknown,
            &[task, prerequisite, "--json"],
        ]
        .concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "schema_version": 2, "ok": false, "command": format!("task {action}"),
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "An argument or command is not recognized.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }
    let literal = sandbox.run(&[
        "task",
        "add-dependency",
        "--unknown=--json",
        task,
        prerequisite,
    ]);
    assert_eq!(literal.status.code(), Some(2));
    assert!(literal.stdout.is_empty());
    assert!(!literal.stderr.is_empty());
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let mut args: Vec<_> = ["task", "add-dependency", task, prerequisite, "--json"]
            .into_iter()
            .map(OsString::from)
            .collect();
        args[3] = OsString::from_vec(vec![255]);
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "task add-dependency");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }
    sandbox.assert_empty();
}

#[test]
fn unknown_project_write_options_keep_the_late_envelope() {
    let sandbox = Sandbox::new();
    let project = "01900000-0000-7000-8000-000000000003";
    let task = "01900000-0000-7000-8000-000000000004";
    for (command, args) in [
        (
            "project create",
            &["project", "create", "--unknown=synthetic"][..],
        ),
        (
            "project create",
            &[
                "project",
                "create",
                "--name",
                "Fixture",
                "--unknown",
                "synthetic",
            ],
        ),
        (
            "project add-task",
            &[
                "project",
                "add-task",
                "--unknown=--contract=1",
                project,
                task,
            ],
        ),
        (
            "project add-task",
            &[
                "project",
                "add-task",
                "--unknown",
                "synthetic",
                project,
                task,
            ],
        ),
        (
            "project add-task",
            &["project", "add-task", "--unknown", project, task],
        ),
    ] {
        let args = [args, &["--json"]].concat();
        let result = sandbox.run(&args);
        assert_eq!(result.status.code(), Some(2), "{args:?}");
        assert!(result.stderr.is_empty(), "{args:?}: {result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "schema_version": 2, "ok": false, "command": command,
                "error": {
                    "code": "INVALID_ARGUMENT",
                    "message": "An argument or command is not recognized.",
                },
                "warnings": [],
            }),
            "{args:?}",
        );
    }
    let literal = sandbox.run(&["project", "create", "--unknown=--json"]);
    assert_eq!(literal.status.code(), Some(2));
    assert!(literal.stdout.is_empty());
    assert!(!literal.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn malformed_project_write_values_keep_the_envelope() {
    let sandbox = Sandbox::new();
    let workspace = "01900000-0000-7000-8000-000000000001";
    let project = "01900000-0000-7000-8000-000000000002";
    let task = "01900000-0000-7000-8000-000000000003";
    let binding = [
        "--workspace",
        ".",
        "--workspace-id",
        workspace,
        "--database",
        "fixture",
        "--port",
        "3307",
        "--actor",
        "fixture",
        "--request-id",
        task,
        "--evidence-file",
        "fixture.json",
    ];
    let create = [&["project", "create", "--name", "Fixture"][..], &binding].concat();
    let add = [
        &[
            "project",
            "add-task",
            project,
            task,
            "--area",
            workspace,
            "--if-match",
            "fixture",
        ][..],
        &binding,
    ]
    .concat();
    for (command, invalid) in [
        (&create, &["--project", "BAD!"][..]),
        (&create, &["--name", "fixture-copy"]),
        (&create, &["unexpected-position"]),
        (&add, &["--area", workspace]),
        (&add, &["unexpected-position"]),
    ] {
        for args in [
            [&["--json"][..], command, invalid].concat(),
            [&command[..], invalid, &["--json"]].concat(),
        ] {
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2, "{args:?}");
            assert_eq!(report["command"], format!("project {}", command[1]));
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        for (command, index) in [(&create, 3), (&add, 2)] {
            let mut invalid: Vec<_> = command.iter().map(OsString::from).collect();
            invalid[index] = OsString::from_vec(vec![255]);
            invalid.extend(["--json"].into_iter().map(OsString::from));
            let output = sandbox.run(&invalid);
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], format!("project {}", command[1]));
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        }
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_bot_register_keeps_the_late_envelope() {
    let sandbox = Sandbox::new();
    for command in [["help", "bot", "register"], ["bot", "help", "register"]] {
        for args in [
            command.to_vec(),
            [&["--workspace", "task"][..], &command].concat(),
        ] {
            let help = sandbox.run(&args);
            assert!(help.status.success(), "{args:?}: {help:?}");
            assert!(String::from_utf8_lossy(&help.stdout).contains("--asset-revision"));
            assert!(help.stderr.is_empty());
        }
    }
    let command = ["bot", "register", "--slug", "fixture"];
    let selectors = ["--json"];
    for invalid in [
        &["--unknown=--contract=1"][..],
        &["--slug", "duplicate-slug"],
        &["unexpected-position"],
    ] {
        let args = [&command[..], invalid, &selectors].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "bot register");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }
    let literal = sandbox.run(&["bot", "register", "--unknown=--json"]);
    assert_eq!(literal.status.code(), Some(2));
    assert!(literal.stdout.is_empty());
    assert!(!literal.stderr.is_empty());
    sandbox.assert_empty();
}

#[test]
fn bot_retire_uses_only_the_help_and_error_surface() {
    let sandbox = Sandbox::new();
    for command in [
        ["bot", "retire", "--help"],
        ["help", "bot", "retire"],
        ["bot", "help", "retire"],
    ] {
        let output = sandbox.run(&command);
        assert!(output.status.success(), "{command:?}: {output:?}");
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains("--if-match") && help.contains("--evidence-file"));
    }
    for invalid in [
        &[][..],
        &["--if-match", "duplicate"][..],
        &["--unknown", "ignored-value"][..],
        &["--unknown=--contract=1"][..],
        &["extra-position"][..],
    ] {
        let output = sandbox.run(
            &[
                &["bot", "retire", "fixture", "--if-match", "revision"][..],
                invalid,
                &["--json"],
            ]
            .concat(),
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "bot retire");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    }
    sandbox.assert_empty();
}

#[test]
fn unknown_project_long_option_recovery_keeps_literals() {
    let sandbox = Sandbox::new();
    for args in [
        &["project", "list", "--unknown=--json"][..],
        &["project", "list", "--status=--json", "--unknown"],
        &["project", "list", "--unknown", "--", "--json"],
        &["project", "show", "--unknown", "--", "--json"],
        &["project", "list", "--", "--unknown", "--json"],
        &["project", "list", "--unknown", "value", "--json"],
        &["--unknown", "project", "list", "--json"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            output
                .stderr
                .starts_with(b"error: An argument or command is not recognized.\n"),
            "{args:?}",
        );
    }
    for args in [
        &["--json", "project", "list", "--unknown=--contract=2"][..],
        &["--json", "project", "show", "--unknown", "--"],
    ] {
        let output = sandbox.run(args);
        assert_json_failure(
            &output,
            args,
            &format!("project {}", args[2]),
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn duplicate_and_missing_config_scope_options_preserve_parse_errors() {
    let sandbox = Sandbox::new();
    let command = ["config", "show"];
    let selectors = ["--json"];
    let area = "01900000-0000-7000-8000-000000000001";
    for (invalid, message) in [
        (&["--area", area, "--area", area][..], "Arguments conflict."),
        (
            &["--resource", ".", "--resource", "."],
            "Arguments conflict.",
        ),
        (&["--area"], "An argument has a missing or invalid value."),
        (
            &["--resource"],
            "An argument has a missing or invalid value.",
        ),
        (
            &["--resource="],
            "An argument has a missing or invalid value.",
        ),
        (
            &["--area="],
            "CLI --area must be a canonical lowercase UUIDv7.",
        ),
    ] {
        let early = sandbox.run(&[&selectors[..], &command, invalid].concat());
        let late = sandbox.run(&[&command[..], invalid, &selectors].concat());
        for output in [&early, &late] {
            assert_eq!(output.status.code(), Some(2), "{invalid:?}");
            assert!(output.stderr.is_empty(), "{invalid:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2, "{invalid:?}");
            assert_eq!(report["command"], "config show", "{invalid:?}");
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT", "{invalid:?}");
            assert_eq!(report["error"]["message"], message, "{invalid:?}");
        }
        assert_eq!(early.stdout, late.stdout, "{invalid:?}");
    }

    for args in [
        &["--area=--json", "--area"][..],
        &["--resource=--json", "--resource"],
        &["--resource=", "--area=--json"],
        &["--resource=", "--area=--contract"],
    ] {
        let output = sandbox.run(&[&command[..], args, &[]].concat());
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn conversation_show_rejects_default_selection_and_preserves_late_json() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000001";
    let target = [
        "--workspace-id",
        uuid,
        "--database",
        "fixture",
        "--port",
        "3306",
    ];
    let selectors = ["--bot", uuid, "--id", uuid];
    let late = ["--json"];
    let command = ["conversation", "show"];
    let default = sandbox.0.join(".local/share/hive/userdata");
    fs::create_dir_all(&default).unwrap();
    fs::write(
        default.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {uuid}\nschema_version: 1\npolicy_revision: {REVISION}\n"
        ),
    )
    .unwrap();

    #[cfg(target_os = "linux")]
    for (args, code, exit) in [
        (
            [&command[..], &target, &selectors, &late].concat(),
            "INVALID_CONFIG",
            2,
        ),
        (
            [&command[..], &["--workspace", "."], &selectors, &late].concat(),
            "NOT_FOUND",
            3,
        ),
    ] {
        assert_json_failure(&sandbox.run(&args), &args, "conversation show", code, exit);
    }

    for args in [
        [
            &command[..],
            &["--workspace", "."],
            &target,
            &["--bot", uuid],
            &late,
        ]
        .concat(),
        [
            &command[..],
            &["--workspace", "."],
            &target,
            &["--bot=--json", "--id", uuid],
            &late,
        ]
        .concat(),
        [
            &command[..],
            &["--workspace", "."],
            &target,
            &["--bot", uuid, "--id", "private-invalid-selector"],
            &late,
        ]
        .concat(),
    ] {
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert!(output.stderr.is_empty());
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "conversation show");
        assert_eq!(report["ok"], false);
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
        assert!(
            !String::from_utf8(output.stdout)
                .unwrap()
                .contains("private-invalid-selector")
        );
    }

    let literal = [
        &command[..],
        &["--workspace", "."],
        &target,
        &["--bot=--json", "--id", uuid],
    ]
    .concat();
    let output = sandbox.run(&literal);
    assert!(output.stdout.is_empty());
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn conversation_show_recovers_json_for_duplicate_and_hyphenated_selectors() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000001";
    let command = [
        "conversation",
        "show",
        "--workspace",
        ".",
        "--workspace-id",
        uuid,
        "--database",
        "fixture",
        "--port",
        "3306",
    ];
    let late = ["--json"];
    for selectors in [
        &["--bot", uuid, "--bot", uuid, "--id", uuid][..],
        &[
            "--bot",
            uuid,
            "--id",
            uuid,
            "--id",
            "private-invalid-selector",
        ],
        &["--bot", "-invalid", "--id", uuid],
        &["--bot", uuid, "--id", "-invalid"],
        &["--bot", uuid, "--bot=--json", "--id", uuid],
        &["--bot", uuid, "--id", uuid, "--id=--contract"],
        &["--bot=-invalid", "--id", uuid],
        &["--bot", uuid, "--id=-invalid"],
        &["--bot", uuid, "--id"],
        &["--id", uuid, "--bot"],
    ] {
        let args = [&command[..], selectors, &late].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "conversation show");
        assert_eq!(report["ok"], false);
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains("-invalid"));
    }

    for selectors in [
        &["--bot", uuid, "--bot=--json", "--id", uuid][..],
        &["--bot", "123", "--id", uuid, "--id=--json"],
        &["--bot", "-invalid", "--id", uuid, "--", "--json"],
        &["--bot", uuid, "--id", uuid, "--id", uuid, "--", "--json"],
        &["--bot", uuid, "--id", uuid, "--id", "--", "--json"],
    ] {
        let args = [&command[..], selectors].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("-invalid"));
    }
    sandbox.assert_empty();
}

#[test]
fn conversation_show_recovers_output_for_target_and_scope_errors() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000001";
    fs::write(
        sandbox.0.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {uuid}\nschema_version: 1\npolicy_revision: {REVISION}\n"
        ),
    )
    .unwrap();
    let command = ["conversation", "show"];
    let output_options = ["--json"];
    let target = [
        ["--workspace", "."],
        ["--workspace-id", uuid],
        ["--database", "fixture"],
        ["--port", "3306"],
        ["--bot", uuid],
        ["--id", uuid],
    ];
    let check = |args: &[&str]| {
        let output = sandbox.run(args);
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}\n{output:?}"));
        assert!(output.status.code().is_some_and(|code| code != 0));
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "conversation show", "{args:?}");
        assert_eq!(report["ok"], false, "{args:?}");
        assert!(report.get("data").is_none(), "{args:?}");
        let message = report["error"]["message"].as_str().unwrap();
        for private in ["INVALID", "-hidden", "private-selector", "other-copy"] {
            assert!(!message.contains(private), "{report}");
        }
        (output.status.code(), report)
    };

    for (flag, valid, duplicate, invalid, root_allowed) in [
        ("--port", "3306", "3306", "private-selector", false),
        (
            "--database",
            "fixture",
            "fixture",
            "private-selector!",
            false,
        ),
        ("--workspace-id", uuid, uuid, "private-selector", false),
        ("--bot", uuid, uuid, "private-selector", false),
        ("--id", uuid, uuid, "private-selector", false),
        (
            "--workspace",
            ".",
            "other-copy",
            "https://private-selector",
            true,
        ),
        (
            "--project",
            "example-project",
            "other-project",
            "INVALID",
            true,
        ),
    ] {
        let other = target
            .iter()
            .filter(|pair| pair[0] != flag)
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        let empty = format!("{flag}=");
        for (values, expected_message) in [
            (
                &[flag, valid, flag, duplicate][..],
                (!root_allowed).then_some("Arguments conflict."),
            ),
            (&[flag, ""], None),
            (&[empty.as_str()], None),
            (&[flag, "-1"], None),
            (
                &[flag, "-hidden"],
                Some("An argument has a missing or invalid value."),
            ),
            (
                &[flag, invalid],
                (flag == "--project").then_some("An argument has a missing or invalid value."),
            ),
        ] {
            for at_root in [false, true] {
                if at_root && !root_allowed {
                    continue;
                }
                let (root, leaf) = if at_root {
                    (values, &[][..])
                } else {
                    (&[][..], values)
                };
                let early = [&output_options[..], root, &command, &other, leaf].concat();
                let late = [root, &command, &other, leaf, &output_options].concat();
                let early = check(&early);
                let late = check(&late);
                assert_eq!(early, late, "{flag} {values:?} at_root={at_root}");
                if let Some(message) = expected_message {
                    assert_eq!(late.0, Some(2));
                    assert_eq!(late.1["error"]["code"], "INVALID_ARGUMENT");
                    assert_eq!(late.1["error"]["message"], message, "{flag} {values:?}");
                }
            }
        }

        for at_root in [false, true] {
            if at_root && !root_allowed {
                continue;
            }
            let literal = format!("{flag}=--json");
            let literal = [literal.as_str()];
            let (root, leaf) = if at_root {
                (&literal[..], &[][..])
            } else {
                (&[][..], &literal[..])
            };
            let args = [
                root,
                &command,
                &other,
                &["--port", "3306", "--port", "3306"],
                leaf,
                &[],
            ]
            .concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stdout.is_empty(), "{args:?}");
            assert!(!output.stderr.is_empty(), "{args:?}");
        }
    }
}

#[test]
fn soul_inspection_checks_uuid_before_resolving_a_target() {
    let sandbox = Sandbox::new();
    for endpoint in [
        &["--work-root", "missing-selected-root"][..],
        &[
            "--workspace",
            "missing-copy",
            "--workspace-id",
            "01900000-0000-7000-8000-000000000001",
            "--database",
            "db",
            "--port",
            "3307",
        ],
    ] {
        let mut args = vec![
            "--json",
            "bot",
            "show",
            "not-a-uuid",
            "--asset-commit",
            REVISION,
        ];
        args.extend_from_slice(endpoint);
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{report}");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert_eq!(
            report["error"]["message"],
            "Use an exact lowercase UUIDv7 for the Bot ID."
        );
        assert!(output.stderr.is_empty());
    }
    sandbox.assert_empty();
}

#[test]
fn label_list_preserves_scope_and_output_boundaries() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    let target = [
        "--workspace-id",
        id,
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let command = ["label", "list"];
    let selectors = ["--json"];
    for (options, code) in [
        (&[][..], "INVALID_ARGUMENT"),
        (&["--all", "--task", id][..], "AMBIGUOUS_SCOPE"),
        (&["--area", "#1"][..], "INVALID_ARGUMENT"),
        (&["--project", "BAD!"][..], "INVALID_ARGUMENT"),
        (
            &["--task", "01900000-0000-7000-8000-00000000000A"][..],
            "INVALID_ARGUMENT",
        ),
        (&["--all", "--limit", "101"][..], "INVALID_ARGUMENT"),
        (&["--all", "--limit", "-1"][..], "INVALID_ARGUMENT"),
        (&["--all", "--limit"][..], "INVALID_ARGUMENT"),
        (&["--all", "--json=false"][..], "INVALID_ARGUMENT"),
        (&["--all", "--unknown=--json"][..], "INVALID_ARGUMENT"),
        (&["--all", "--status", "active"][..], "INVALID_ARGUMENT"),
        (&["--status", "active", "--all"][..], "INVALID_ARGUMENT"),
        (&["--all", "--status"][..], "INVALID_ARGUMENT"),
    ] {
        let args = [&command[..], &target, options].concat();
        let late = sandbox.run(&[&args[..], &selectors].concat());
        let early = sandbox.run(&[&selectors[..], &args].concat());
        let report: Value = serde_json::from_slice(&late.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {late:?}"));
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "label list");
        assert_eq!(report["error"]["code"], code, "{args:?}");
        if options.contains(&"--status") {
            assert_eq!(
                report["error"]["message"],
                "An argument or command is not recognized."
            );
        }
        assert!(late.stderr.is_empty());
        assert_eq!(late.stdout, early.stdout, "{args:?}: {early:?}");
        assert_eq!(late.status.code(), Some(2));
    }
    let missing_target = sandbox.run(&[&command[..], &["--all"], &selectors].concat());
    let report: Value = serde_json::from_slice(&missing_target.stdout).unwrap();
    let (code, status) = CONFIGURED_SETUP_ERROR;
    assert_eq!(report["error"]["code"], code);
    assert_eq!(missing_target.status.code(), Some(status));

    for options in [
        &["--task=--json"][..],
        &["--all", "--unknown=--json"][..],
        &["--", "--json"][..],
        &["--status", "active", "--", "--json"][..],
    ] {
        let output = sandbox.run(&[&command[..], options].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    }

    sandbox.assert_empty();
}

#[test]
fn conversation_list_recovers_scoped_output_without_consuming_values_as_flags() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000001";
    let command = [
        "conversation",
        "list",
        "--workspace",
        ".",
        "--workspace-id",
        uuid,
        "--database",
        "fixture",
        "--port",
        "3306",
    ];
    for malformed in [
        vec!["--bot", uuid, "--limit", "0"],
        vec!["--bot", uuid, "--limit", "101"],
        vec!["--bot", uuid, "--limit", "-private-value"],
        vec!["--bot", uuid, "--limit", "2", "--limit", "2"],
        vec!["--bot", uuid, "--cursor"],
        vec!["--bot", "-private-value"],
        vec!["--bot", uuid, "--project", "INVALID"],
        vec!["--bot", uuid, "--private-value"],
    ] {
        let args = [&command[..], &malformed[..], &["--json"]].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "conversation list");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
        assert!(
            !String::from_utf8(output.stdout)
                .unwrap()
                .contains("private-value")
        );
    }
    for tail in [
        &["--bot=--json"][..],
        &["--bot", uuid, "--limit", "0", "--", "--json"],
    ] {
        let output = sandbox.run(&[&command[..], tail].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    let args = ["--json", "conversation", "list", "--bot", uuid];
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "conversation list",
        if cfg!(target_os = "linux") {
            "INVALID_CONFIG"
        } else {
            "NOT_IMPLEMENTED"
        },
        if cfg!(target_os = "linux") { 2 } else { 7 },
    );
    sandbox.assert_empty();
}

#[test]
fn workspace_init_recovers_output_flags_after_an_unknown_option_value() {
    let sandbox = Sandbox::new();
    let command = ["workspace", "init"];
    let unknown = ["--database", "fixture"];
    let options = ["--json"];
    let mut original_error = None;
    for args in [
        [&options[..], &command, &unknown].concat(),
        [&command[..], &unknown, &options].concat(),
        [&command[..], &["--database"], &options].concat(),
        [&command[..], &["--database=--"], &options].concat(),
        [&command[..], &unknown, &options, &["--", "--target=after"]].concat(),
    ] {
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "workspace init");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert_eq!(
            report["error"]["message"],
            "An argument or command is not recognized."
        );
        assert_eq!(
            original_error.get_or_insert_with(|| report["error"].clone()),
            &report["error"]
        );
    }

    for tail in [
        &["--database=--json"][..],
        &[&unknown[..], &["--", "--json"]].concat(),
    ] {
        let output = sandbox.run(&[&command[..], tail].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    for tail in [
        &["--database=--contract", "2"][..],
        &[&unknown[..], &["--"]].concat(),
    ] {
        let output = sandbox.run(&[&["--json"][..], &command, tail].concat());
        assert_eq!(output.status.code(), Some(2));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "workspace init");
    }
    sandbox.assert_empty();
}

#[test]
fn workspace_recovers_output_flags_after_a_duplicate_target() {
    let sandbox = Sandbox::new();
    let options = ["--json"];
    for (command, name, flag) in [
        (
            &["workspace", "status"][..],
            "workspace status",
            "--database",
        ),
        (
            &["workspace", "start", "--workspace", ".", "--port", "3307"][..],
            "workspace start",
            "--dolt-bin",
        ),
    ] {
        let duplicate = [flag, "a", flag, "b"];
        let after_terminator = format!("{flag}=c");
        let mut original_error = None;
        for args in [
            [&options[..], command, &duplicate].concat(),
            [command, &duplicate, &options].concat(),
            [
                command,
                &duplicate,
                &options,
                &["--", after_terminator.as_str()],
            ]
            .concat(),
        ] {
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}");
            assert!(output.stderr.is_empty(), "{args:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], name);
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
            assert_eq!(
                original_error.get_or_insert_with(|| report["error"].clone()),
                &report["error"]
            );
        }

        let literal_json = format!("{flag}=--json");
        let output =
            sandbox.run(&[command, &[literal_json.as_str(), flag, "b", "--", "--json"]].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(name));

        let literal_contract = format!("{flag}=--contract");
        for tail in [
            &[literal_contract.as_str(), flag, "b"][..],
            &[&duplicate[..], &["--", "--json"]].concat(),
        ] {
            let output = sandbox.run(&[&["--json"][..], command, tail].concat());
            assert_eq!(output.status.code(), Some(2));
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], name);
        }
    }
    sandbox.assert_empty();
}

#[test]
fn storage_migrations_require_one_explicit_workspace() {
    let sandbox = Sandbox::new();
    for command in [
        "migrate-project-slugs",
        "migrate-task-schemas",
        "migrate-task-artifacts",
    ] {
        for options in [&[][..], &["--workspace", ".", "--project", "private"]] {
            let args = [&["--json", "workspace", command][..], options].concat();
            assert_json_failure(
                &sandbox.run(&args),
                &args,
                &format!("workspace {command}"),
                "INVALID_ARGUMENT",
                2,
            );
        }
    }
    sandbox.assert_empty();
}

#[test]
fn workspace_rejects_removed_migration_commands() {
    let sandbox = Sandbox::new();
    let help = sandbox.run(&["workspace", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();

    for command in ["migration-preflight", "migration-plan", "migration-stage"] {
        assert!(!help.contains(command), "{help}");
        for suffix in [&[][..], &["--help"][..]] {
            let args = [&["workspace", command][..], suffix].concat();
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "hive {args:?}: {output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("An argument or command is not recognized."),
                "{output:?}"
            );
        }
    }
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[path = "cli/previous_boot.rs"]
mod previous_boot;

#[test]
fn workspace_recover_requires_an_explicit_workspace_and_one_mode() {
    let sandbox = Sandbox::new();
    let help = sandbox.run(&["workspace", "recover", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(
        help.contains("--dolt-bin") && help.contains("--previous-boot"),
        "{help}"
    );
    for options in [
        &["--dolt-bin", "/fixture"][..],
        &["--previous-boot"],
        &["--workspace", "."],
        &[
            "--workspace",
            ".",
            "--previous-boot",
            "--dolt-bin",
            "/fixture",
        ],
    ] {
        let args = [&["--json", "workspace", "recover"][..], options].concat();
        let output = sandbox.run(&args);
        assert_json_failure(&output, &args, "workspace recover", "INVALID_ARGUMENT", 2);
        assert!(output.stderr.is_empty());
    }
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
fn private(path: &std::path::Path, bytes: impl AsRef<[u8]>) {
    use std::os::unix::fs::PermissionsExt;

    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(target_os = "linux")]
const WORKSPACE_ID: &str = "01900000-0000-7000-8000-000000000001";

#[cfg(target_os = "linux")]
fn registered_workspace(sandbox: &Sandbox) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::DirBuilderExt;

    let workspace = sandbox.0.join("workspace");
    let descriptor = format!(
        "version: 2\nworkspace_id: {WORKSPACE_ID}\nschema_version: 1\npolicy_revision: {}\n",
        "a".repeat(40)
    );
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("hive-workspace.yml"), descriptor).unwrap();
    let workspace = workspace.canonicalize().unwrap();
    let state = sandbox
        .0
        .join(".local/state/hive/workspaces")
        .join(WORKSPACE_ID);
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&state)
        .unwrap();
    let registration = serde_json::json!({
        "version": 2, "workspace_id": WORKSPACE_ID, "workspace_root": workspace
    });
    private(&state.join("active-root.json"), registration.to_string());
    private(&state.join("lock"), b"");
    (workspace, state)
}

#[cfg(target_os = "linux")]
#[test]
fn workspace_recover_keeps_the_marker_on_unavailable_evidence() {
    let sandbox = Sandbox::new();
    let (workspace, state) = registered_workspace(&sandbox);
    let copy = sandbox.0.join("workspace-copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(
        workspace.join("hive-workspace.yml"),
        copy.join("hive-workspace.yml"),
    )
    .unwrap();
    let marker = state.join("pending-request.json");
    let marker_bytes = b"synthetic pending bytes\r\n";
    private(&marker, marker_bytes);

    let check = |target, command: &[&str], code, exit| {
        let base = ["--json", "--workspace", target, "workspace"];
        let output = sandbox.run(&[&base[..], command].concat());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(exit), "{report}");
        assert_eq!(report["error"]["code"], code, "{report}");
        assert!(!report.to_string().contains("synthetic pending bytes"));
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
    };
    let recover = ["recover", "--dolt-bin", "/fixture-dolt"];
    let uncertain = || check("workspace", &recover, "COMMIT_UNCERTAIN", 8);
    check("workspace-copy", &recover, "AUTHORITY_UNVERIFIED", 7);
    uncertain(); // Missing database directory.

    let manifest = workspace.join("db/.dolt/noms/manifest");
    fs::create_dir_all(&manifest).unwrap();
    uncertain(); // The manifest has an invalid file type.
    fs::remove_dir(&manifest).unwrap();
    fs::write(&manifest, b"synthetic manifest").unwrap();

    let starting = state.join("starting");
    private(&starting, b"synthetic interrupted launch");
    uncertain();
    fs::remove_file(starting).unwrap();

    let server = state.join("server.json");
    private(&server, b"{");
    uncertain();
    check("workspace", &["stop"], "INVALID_CONFIG", 2);
    check(
        "workspace",
        &["start", "--dolt-bin", "/fixture-dolt", "--port", "3307"],
        "INVALID_CONFIG",
        2,
    );
    fs::remove_file(server).unwrap();

    uncertain(); // Missing stop proof.
    private(&state.join("stopped-request.json"), b"{");
    uncertain(); // Corrupt stop proof.
}

#[test]
fn conversation_export_preserves_error_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let uuid = "01900000-0000-7000-8000-000000000001";
    let command = [
        "conversation",
        "export",
        "--workspace",
        ".",
        "--workspace-id",
        uuid,
        "--database",
        "fixture",
        "--port",
        "3306",
        "--bot",
        uuid,
        "--id",
        uuid,
    ];
    let late = ["--json"];
    for destination in [
        &[][..],
        &["--destination"],
        &["--destination="],
        &["--destination", "-synthetic-path"],
        &["--destination", "first.md", "--destination=--json"],
        &["--destination", "list", "--destination=--json"],
        &["--destination=--json", "--bot", "synthetic-invalid"],
    ] {
        let args = [&command[..], destination, &late].concat();
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}\n{output:?}"));
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "conversation export");
        assert_eq!(report["ok"], false);
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
        assert!(
            !String::from_utf8(output.stdout)
                .unwrap()
                .contains("synthetic-")
        );
    }

    for suffix in [
        &["--destination=--json", "--bot", "synthetic-invalid"][..],
        &["--destination", "-synthetic-path", "--", "--json"],
    ] {
        let output = sandbox.run(&[&command[..], suffix].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("synthetic-"));
    }

    let legacy = [&command[..], &["--destination=--contract", "--json"]].concat();
    let output = sandbox.run(&legacy);
    assert_json_failure(&output, &legacy, "conversation export", "NOT_FOUND", 3);
    sandbox.assert_empty();
}

#[test]
fn configured_planning_writes_only_default_the_connection() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    let other = "01900000-0000-7000-8000-000000000002";
    let first_revision = format!("{id}={id}");
    let second_revision = format!("{other}={other}");
    let request = [
        "--actor",
        "fixture",
        "--request-id",
        id,
        "--evidence-file",
        FILE,
        "--json",
    ];
    for (command, selectors) in [
        (["project", "create"], vec!["--name", "Synthetic"]),
        (
            ["area", "create"],
            vec!["--slug", "synthetic", "--name", "Synthetic"],
        ),
        (
            ["project", "add-task"],
            vec![
                id,
                other,
                "--area",
                id,
                "--if-match",
                &first_revision,
                "--if-match",
                &second_revision,
            ],
        ),
        (
            ["task", "add-dependency"],
            vec![
                id,
                other,
                "--area",
                id,
                "--prerequisite-area",
                other,
                "--if-match",
                &first_revision,
                "--if-match",
                &second_revision,
            ],
        ),
        (
            ["task", "remove-dependency"],
            vec![
                id,
                other,
                "--area",
                id,
                "--prerequisite-area",
                other,
                "--if-match",
                &first_revision,
                "--if-match",
                &second_revision,
            ],
        ),
        (
            ["task", "set-parent"],
            vec![
                id,
                "--area",
                id,
                "--parent",
                other,
                "--parent-area",
                other,
                "--if-match",
                &first_revision,
                "--if-match",
                &second_revision,
            ],
        ),
    ] {
        let args = [command.as_slice(), selectors.as_slice(), &request].concat();
        let (code, status) = CONFIGURED_SETUP_ERROR;
        assert_json_failure(&sandbox.run(&args), &args, &command.join(" "), code, status);
        if let Some(owning_area) = selectors.iter().position(|arg| *arg == "--area") {
            let mut missing = selectors;
            missing.drain(owning_area..owning_area + 2);
            let args = [command.as_slice(), missing.as_slice(), &request].concat();
            assert_json_failure(
                &sandbox.run(&args),
                &args,
                &command.join(" "),
                "INVALID_ARGUMENT",
                2,
            );
        }
    }
    sandbox.assert_empty();
}

#[test]
fn operation_show_requires_and_exact_current_selection() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    for (request, extra, exit, code) in [
        ("INVALID", &[][..], 2, "INVALID_ARGUMENT"),
        (id, &["--project", "fixture"][..], 2, "INVALID_ARGUMENT"),
        (id, &["--issue", id][..], 2, "INVALID_ARGUMENT"),
        (id, &[][..], 7, "AUTHORITY_UNVERIFIED"),
    ] {
        let mut args = vec![
            "--json",
            "--workspace",
            "fixture",
            "operation",
            "show",
            request,
            "--workspace-id",
            id,
            "--database",
            "db",
            "--port",
            "12345",
            "--area",
            id,
            "--task",
            id,
            "--invocation-id",
            id,
            "--actor",
            "fixture-actor",
        ];
        args.extend(extra);
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(exit), "{report}");
        assert_eq!(report["command"], "operation show");
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["error"]["code"], code);
        assert!(report.get("data").is_none());
    }
    sandbox.assert_empty();
}

#[test]
fn task_note_requires_a_selected_workspace_and_a_progress_kind() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    let matched = format!("{id}={id}");
    let args = [
        "--json",
        "--workspace",
        "fixture",
        "task",
        "note",
        id,
        "--kind",
        "transition",
        "--area",
        id,
        "--claim",
        id,
        "--actor",
        "fixture-holder",
        "--if-match",
        &matched,
        "--request-id",
        id,
        "--file",
        "synthetic-body",
        "--evidence-file",
        "synthetic-decision",
        "--workspace-id",
        id,
        "--database",
        "db",
        "--port",
        "12345",
    ];
    let v2 = [&[], &args[..]].concat();
    let mut no_workspace = [&["--json"], &args[3..]].concat();
    *no_workspace
        .iter_mut()
        .find(|arg| **arg == "transition")
        .unwrap() = "progress";
    for (selected, (code, status)) in [
        (v2, ("INVALID_ARGUMENT", 2)),
        (no_workspace, CONFIGURED_SETUP_ERROR),
    ] {
        assert_json_failure(
            &sandbox.run(&selected),
            &selected,
            "task note",
            code,
            status,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn task_note_help_lists_progress_options() {
    let sandbox = Sandbox::new();
    for (args, expected) in [
        (&["task", "--help"][..], "Append a scoped progress note"),
        (
            &["task", "note", "--help"][..],
            "Choose progress, evidence or handoff",
        ),
        (&["task", "note", "--help"][..], "hive task note"),
        (&["help", "task", "note"][..], "--evidence-file"),
    ] {
        let help = sandbox.run(args);
        assert!(help.status.success(), "{args:?}: {help:?}");
        assert!(help.stderr.is_empty());
        assert!(String::from_utf8(help.stdout).unwrap().contains(expected));
    }
    sandbox.assert_empty();
}

#[test]
fn conversation_import_help_exposes_explicit_input() {
    let sandbox = Sandbox::new();
    for args in [
        ["conversation", "import", "--help"],
        ["help", "conversation", "import"],
    ] {
        let help = sandbox.run(&args);
        assert!(help.status.success());
        let help = String::from_utf8(help.stdout).unwrap();
        assert!(help.contains("Usage: hive conversation import"));
        assert!(help.contains("--stdin"));
    }
    let help = sandbox.run(&["conversation", "--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout).unwrap().contains("import"));
    sandbox.assert_empty();
}

#[test]
fn operation_help_is_available_at_all_depths() {
    let sandbox = Sandbox::new();
    for (args, expected) in [
        (&["--help"][..], "Inspect durable request outcomes."),
        (&["operation", "--help"][..], "Inspect the durable outcome"),
        (&["operation", "show", "--help"][..], "hive operation show"),
        (&["help", "operation", "show"][..], "REQUEST_ID"),
    ] {
        let help = sandbox.run(args);
        assert!(help.status.success(), "{args:?}: {:?}", help);
        assert!(help.stderr.is_empty());
        assert!(
            String::from_utf8(help.stdout).unwrap().contains(expected),
            "{args:?}"
        );
    }
    sandbox.assert_empty();
}

#[test]
fn task_create_help_and_parser_expose_current_options() {
    let sandbox = Sandbox::new();
    for args in [
        &["help", "task", "create"][..],
        &["task", "create", "--help"][..],
    ] {
        let help = sandbox.run(args);
        assert!(help.status.success(), "{args:?}: {help:?}");
        let text = String::from_utf8(help.stdout).unwrap();
        assert!(text.contains("[possible values: epic, feature, task, bug]"));
        assert!(text.contains("--evidence-file"));
        assert!(!text.contains("--claim") && !text.contains("--if-match"));
    }

    let invalid = sandbox.run(&[
        "task",
        "create",
        "--json",
        "--type",
        "TASK",
        "--title",
        "Fixture",
        "--builtin",
        "hivetask-rpi-lite",
        "--actor",
        "fixture",
        "--request-id",
        "01900000-0000-7000-8000-000000000003",
        "--preview",
    ]);
    let report: Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert_eq!(report["command"], "task create");
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    sandbox.assert_empty();
}

#[test]
fn direct_and_draft_task_creation_require_one_schema_selection() {
    let sandbox = Sandbox::new();
    for (command, base) in [
        (
            "task create",
            &[
                "task",
                "create",
                "--type",
                "task",
                "--actor",
                "fixture",
                "--request-id",
                "01900000-0000-7000-8000-000000000003",
                "--preview",
            ][..],
        ),
        ("draft new", &["draft", "new", "task"][..]),
    ] {
        let help = sandbox.run(&[&base[..2], &["--help"]].concat());
        assert!(help.status.success(), "{command}: {help:?}");
        let text = String::from_utf8(help.stdout).unwrap();
        for option in ["--builtin", "--schema-file", "--skill"] {
            assert!(text.contains(option), "{command}: {text}");
        }
        for selection in [
            &[][..],
            &["--skill", "extra"],
            &[
                "--builtin",
                "hivetask-rpi-lite",
                "--schema-file",
                "workflow.yml",
            ],
        ] {
            let args = [&["--json"][..], base, &["--title", "Fixture"], selection].concat();
            assert_json_failure(&sandbox.run(&args), &args, command, "INVALID_ARGUMENT", 2);
        }
    }
    sandbox.assert_empty();
}

#[test]
fn repeated_draft_document_name_preserves_output_selection() {
    let sandbox = Sandbox::new();
    let duplicate = [
        "draft",
        "new",
        "artifact",
        "--title",
        "Plan",
        "--scope",
        "task:01900000-0000-7000-8000-000000000003",
        "--name",
        "plan.md",
        "--name",
        "result.md",
    ];
    for args in [
        [&["--json"][..], &duplicate].concat(),
        [&duplicate[..], &["--json"]].concat(),
    ] {
        let output = sandbox.run(&args);
        assert_json_failure(&output, &args, "draft new", "INVALID_ARGUMENT", 2);
        assert!(output.stderr.is_empty());
    }
    for literal in [&["--", "--json"][..], &["--scope=--json"]] {
        let output = sandbox.run(&[&duplicate[..], literal].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    sandbox.assert_empty();
}

#[test]
fn task_transitions_are_scoped_to_task_commands() {
    let sandbox = Sandbox::new();
    for (action, holder) in [("select", false), ("claim", true)] {
        let help = sandbox.run(&["task", action, "--help"]);
        assert!(help.status.success(), "{help:?}");
        let text = String::from_utf8(help.stdout).unwrap();
        assert!(text.contains("--if-match") && text.contains("--evidence-file"));
        assert_eq!(text.contains("--holder"), holder);

        for invalid in ["unexpected-position", "--unknown=--json"] {
            let args = [
                "task",
                action,
                "01900000-0000-7000-8000-000000000001",
                invalid,
                "--json",
            ];
            let output = sandbox.run(&args);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
            assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], format!("task {action}"));
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        }

        let root_help = sandbox.run(&["--help"]);
        let text = String::from_utf8(root_help.stdout).unwrap();
        assert!(!text.contains(&format!("task-{action}")));
    }
    sandbox.assert_empty();
}

#[test]
fn dolt_artifact_update_requires_one_explicit_body_and_revision() {
    let sandbox = Sandbox::new();
    let target = "01900000-0000-7000-8000-000000000001";
    let artifact = "01900000-0000-7000-8000-000000000002";
    let expected = format!("{artifact}=artifact-r1");
    let base = [
        "artifact",
        "update",
        artifact,
        "--json",
        "--workspace",
        WORKSPACE,
        "--workspace-id",
        target,
        "--database",
        "db",
        "--port",
        "3307",
        "--actor",
        "fixture-actor",
        "--request-id",
        target,
        "--evidence-file",
        "decision-fixture.json",
    ];
    for invalid in [
        &["--if-match", &expected][..],
        &["--file", FILE][..],
        &[
            "--file",
            FILE,
            "--if-match",
            &expected,
            "--if-match",
            &expected,
        ][..],
        &[
            "--file",
            FILE,
            "--if-match",
            &expected,
            "--title",
            "fixture",
        ][..],
        &["--file", FILE, "--if-match", &expected, "--standalone"][..],
    ] {
        let args = [base.as_slice(), invalid].concat();
        let output = sandbox.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {report}");
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["command"], "artifact update");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
    }
    let args = [base.as_slice(), &["--file", FILE, "--if-match", &expected]].concat();
    let output = sandbox.run(&args);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(3), "{report}");
    assert_eq!(report["command"], "artifact update");
    assert_eq!(report["error"]["code"], "NOT_FOUND");
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[test]
fn task_select_requires_workspace_and_area_for_explicit_dispatch() {
    let sandbox = Sandbox::new();
    let workspace = sandbox.0.to_str().unwrap();
    let id = "01900000-0000-7000-8000-000000000001";
    let revision = format!("{id}={id}");
    let command = [
        "task",
        "select",
        id,
        "--actor",
        "fixture",
        "--request-id",
        id,
        "--if-match",
        &revision,
        "--evidence-file",
        FILE,
        "--json",
        "--workspace-id",
        id,
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    // Only a complete selection reaches the missing workspace descriptor.
    for (options, code, status) in [
        (&["--workspace", workspace][..], "INVALID_CONFIG", 2),
        (&["--area", id], "INVALID_CONFIG", 2),
        (&["--workspace", workspace, "--area", id], "NOT_FOUND", 3),
    ] {
        let args = [command.as_slice(), options].concat();
        assert_json_failure(&sandbox.run(&args), &args, "task select", code, status);
    }
    sandbox.assert_empty();
}

#[test]
fn stopped_task_transitions_keep_output_options_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let task = "01900000-0000-7000-8000-000000000003";
    let output = ["--json"];
    for action in ["release", "recover", "submit"] {
        let command = ["task", action];
        for help in [["help", "task", action], ["task", "help", action]] {
            let report = sandbox.run(&help);
            assert!(report.status.success(), "{help:?} {report:?}");
            assert!(report.stderr.is_empty());
            assert!(String::from_utf8_lossy(&report.stdout).contains("--stop-evidence"));
        }
        for invalid in [
            &["--unknown=--contract=1", task][..],
            &["-Z", task],
            &[task, "--unknown", "--another"],
            &["--unknown=--json", task, "-Z", "--another=--contract=1"],
            &[task, "--claim"],
            &[task, "--holder", "a", "--holder", "b"],
        ] {
            let early = [&output[..], &command, invalid].concat();
            let late = [&command[..], invalid, &output].concat();
            let early = sandbox.run(&early);
            let late = sandbox.run(&late);
            for report in [&early, &late] {
                assert_eq!(report.status.code(), Some(2), "{invalid:?}");
                assert!(report.stderr.is_empty(), "{invalid:?}");
                let envelope: Value = serde_json::from_slice(&report.stdout).unwrap();
                assert_eq!(envelope["schema_version"], 2);
                assert_eq!(envelope["ok"], false);
                assert_eq!(envelope["command"], format!("task {action}"));
                assert_eq!(envelope["error"]["code"], "INVALID_ARGUMENT");
            }
            assert_eq!(early.stdout, late.stdout);
        }
        for literal in [
            &["--stop-evidence=--json", task][..],
            &["--unknown=--json", task],
            &["--unknown=--json", task, "--another"],
            &["--", "--json"],
        ] {
            let report = sandbox.run(&[&command[..], literal].concat());
            assert_eq!(report.status.code(), Some(2));
            assert!(report.stdout.is_empty(), "{literal:?}");
            assert!(!report.stderr.is_empty(), "{literal:?}");
        }
    }
    sandbox.assert_empty();
}

#[test]
fn reviewed_task_commands_preserve_contract_and_literal_boundaries() {
    let sandbox = Sandbox::new();
    let root_help = sandbox.run(&["--help"]);
    assert!(root_help.status.success(), "{root_help:?}");
    let root_help = String::from_utf8(root_help.stdout).unwrap();
    for misplaced in ["task-submit-epic", "task-request-changes", "task-accept"] {
        assert!(!root_help.contains(misplaced), "{root_help}");
    }
    let task = "01900000-0000-7000-8000-000000000003";
    for (action, required) in [
        ("submit-epic", "--evidence"),
        ("request-changes", "--submission"),
        ("accept", "--approval"),
    ] {
        for args in [
            ["task", action, "--help"],
            ["help", "task", action],
            ["task", "help", action],
        ] {
            let help = sandbox.run(&args);
            assert!(help.status.success(), "{help:?}");
            assert!(String::from_utf8_lossy(&help.stdout).contains(required));
        }
        for invalid in [
            &[task, required][..],
            &[task, required, "x", required, "y"],
            &["--unknown=--contract=1", task],
            &["-Z", task],
            &["-Z", task, "--unknown=--contract=1"],
        ] {
            let command = ["task", action];
            let options = ["--json"];
            let early = sandbox.run(&[&options[..], &command, invalid].concat());
            let late = sandbox.run(&[&command[..], invalid, &options].concat());
            assert_eq!(early.stdout, late.stdout, "{action} {invalid:?}");
            for output in [early, late] {
                assert_eq!(output.status.code(), Some(2), "{output:?}");
                assert!(output.stderr.is_empty(), "{output:?}");
                let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(envelope["schema_version"], 2);
                assert_eq!(envelope["command"], format!("task {action}"));
                assert_eq!(envelope["error"]["code"], "INVALID_ARGUMENT");
            }
        }
        for literal in [
            &["--file=--json", task][..],
            &["--unknown=--json", task],
            &["--", "--json"],
        ] {
            let report = sandbox.run(&[&["task", action][..], literal].concat());
            assert_eq!(report.status.code(), Some(2), "{report:?}");
            assert!(report.stdout.is_empty(), "{report:?}");
            assert!(!report.stderr.is_empty(), "{report:?}");
        }
    }
    sandbox.assert_empty();
}

#[test]
fn task_set_parent_keeps_late_errors_and_literal_argument_boundaries() {
    let sandbox = Sandbox::new();
    let task = "01900000-0000-7000-8000-000000000001";
    let parent = "01900000-0000-7000-8000-000000000002";
    let command = [
        "task",
        "set-parent",
        task,
        "--area",
        task,
        "--actor",
        "fixture",
        "--request-id",
        task,
        "--if-match",
        "synthetic-invalid",
        "--workspace",
        ".",
        "--workspace-id",
        task,
        "--database",
        "db",
        "--port",
        "3306",
    ];
    for args in [
        &["help", "task", "set-parent"][..],
        &["help", "task", "set-parent"],
        &["task", "help", "set-parent"],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?} {output:?}");
        assert!(output.stderr.is_empty(), "{args:?} {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("--parent-area"));
    }
    for suffix in [
        &["--clear", "--evidence-file", "fixture.json"][..],
        &["--parent", parent, "--evidence-file", "fixture.json"],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--clear",
            "--evidence-file",
            "fixture.json",
        ],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "-X",
            "--unknown=--contract=1",
            "--evidence-file",
            "fixture.json",
        ],
        &["--parent", "--evidence-file", "fixture.json"],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--evidence-file=--contract",
        ],
        &[
            "--parent",
            parent,
            "--parent",
            parent,
            "--parent-area",
            task,
            "--evidence-file=--json",
        ],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--unknown",
            "synthetic-value",
            "--evidence-file",
            "fixture.json",
        ],
    ] {
        let args = [&command[..], suffix, &["--json"]].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?} {output:?}");
        assert!(output.stderr.is_empty(), "{args:?} {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error} {output:?}"));
        assert_eq!(report["schema_version"], 2, "{args:?}");
        assert_eq!(report["command"], "task set-parent");
        assert_eq!(report["ok"], false);
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(report.get("data").is_none());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-"));
    }
    let unknown = [
        "--unknown=--json",
        "--clear",
        "--evidence-file",
        "fixture.json",
    ];
    let early = sandbox.run(&[&["--json"][..], &command, &unknown].concat());
    let late = sandbox.run(&[&command[..], &unknown, &["--json"]].concat());
    for output in [&early, &late] {
        assert_json_failure(output, &command, "task set-parent", "INVALID_ARGUMENT", 2);
    }
    assert_eq!(early.stdout, late.stdout);
    for suffix in [
        &unknown[..],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--evidence-file=--json",
        ][..],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--evidence-file=--json",
            "--",
            "--json",
        ],
    ] {
        let output = sandbox.run(&[&command[..], suffix].concat());
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty(), "{output:?}");
    }
    let args = [
        &["--json"][..],
        &command[..],
        &[
            "--parent",
            parent,
            "--parent-area",
            task,
            "--evidence-file=--contract=2",
        ],
    ]
    .concat();
    let output = sandbox.run(&args);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    sandbox.assert_empty();
}

#[test]
fn task_reconciliation_preserves_contract_selection_and_structured_errors() {
    let sandbox = Sandbox::new();
    let id = "01900000-0000-7000-8000-000000000001";
    let revision = format!("{id}=fixture-r1");
    for action in ["cancel", "reopen"] {
        for args in [["help", "task", action], ["task", "help", action]] {
            let output = sandbox.run(&args);
            assert!(output.status.success(), "{args:?} {output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("--reason"));
        }
        let command = [
            "task",
            action,
            id,
            "--area",
            id,
            "--actor",
            "fixture",
            "--request-id",
            id,
            "--if-match",
            &revision,
            "--workspace",
            ".",
            "--workspace-id",
            id,
            "--database",
            "db",
            "--port",
            "3306",
            "--evidence-file",
            "fixture.json",
        ];
        for suffix in [
            &[][..],
            &["--reason", "fixture-reason", "--reason", "fixture-reason"][..],
            &["--reason=--json", "--unknown", "fixture-value"][..],
            &["--reason=--json", "-Z", "--unknown=--contract=1"][..],
        ] {
            let output = sandbox.run(&[&command[..], suffix, &["--json"]].concat());
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["schema_version"], 2);
            assert_eq!(report["command"], format!("task {action}"));
            assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
            assert!(!report.to_string().contains("fixture-reason"));
        }
        let output =
            sandbox.run(&[&["--json"][..], &command[..], &["--reason=--contract=2"]].concat());
        assert_eq!(output.status.code(), Some(3));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
    }
    sandbox.assert_empty();
}

#[test]
fn obsolete_routes_and_options_fail_with_the_dolt_json_envelope() {
    let sandbox = Sandbox::new();
    for suffix in [
        &["issue", "list"][..],
        &["issue", "create", "--help"],
        &["project", "add-issue", "--help"],
        &[
            "draft",
            "new",
            "issue",
            "--title",
            "Fixture",
            "--builtin",
            "hivetask-rpi-lite",
        ],
        &[
            "draft",
            "edit",
            "issue",
            "01900000-0000-7000-8000-000000000003",
        ],
        &["memory", "list"],
        &["doctor"],
        &["context"],
        &["config", "bind"],
        &["config", "validate"],
        &["config", "show", "--scope", "user"],
        &["config", "show", "--scope", "project"],
        &["artifact", "add", "fixture"],
        &["artifact", "list", "--standalone"],
        &["--contract", "2", "workspace", "status"],
        &["--at", REVISION, "workspace", "status"],
        &["--authority", "workspace", "status"],
        &["--project-root", ".", "workspace", "status"],
    ] {
        let args = [&["--json"], suffix].concat();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        let error: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(error["schema_version"], 2);
        assert_eq!(error["ok"], false);
        assert_eq!(error["error"]["code"], "INVALID_ARGUMENT");
        assert!(error.get("data").is_none());
    }
    sandbox.assert_empty();
}

#[test]
fn malformed_commands_recover_only_actual_output_flags() {
    let sandbox = Sandbox::new();
    for (command, args) in [
        (
            "config show",
            &["config", "show", "--scope", "synthetic-invalid"][..],
        ),
        (
            "workspace doctor",
            &[
                "workspace",
                "doctor",
                "--target",
                "synthetic-target",
                "--review-probe=synthetic-value",
            ][..],
        ),
        (
            "backup restore",
            &[
                "backup",
                "restore",
                "--source",
                "synthetic-source",
                "--target",
                "synthetic-target",
                "--review-probe=synthetic-value",
            ][..],
        ),
        (
            "backup restore",
            &["backup", "restore", "--review-probe=synthetic-value"][..],
        ),
        (
            "conversation import",
            &[
                "conversation",
                "import",
                "--file",
                "synthetic-file",
                "--review-probe=synthetic-value",
            ][..],
        ),
    ] {
        let text = sandbox.run(args);
        assert_eq!(text.status.code(), Some(2), "{text:?}");
        assert!(text.stdout.is_empty());
        let diagnostic = String::from_utf8(text.stderr).unwrap();
        let first_line = diagnostic.lines().next().unwrap();
        for output_flag in ["--json", "--format=json"] {
            let json_args = [args, &[output_flag]].concat();
            let output = sandbox.run(&json_args);
            assert_json_failure(&output, &json_args, command, "INVALID_ARGUMENT", 2);
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                report["error"]["message"],
                first_line.strip_prefix("error: ").unwrap()
            );
            assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-"));
        }

        let literal = [args, &["--", "--json"]].concat();
        let output = sandbox.run(&literal);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }

    for args in [
        &["config", "show", "--scope=--json"][..],
        &[
            "workspace",
            "doctor",
            "--target=--json",
            "--review-probe=--json",
        ][..],
        &[
            "backup",
            "restore",
            "--source=--json",
            "--target",
            "synthetic-target",
            "--review-probe=literal",
        ][..],
        &[
            "conversation",
            "import",
            "--file=--json",
            "--review-probe=literal",
        ][..],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty());
    }
    sandbox.assert_empty();
}

#[test]
fn obsolete_roles_and_repeated_markers_fail_even_with_late_json() {
    let sandbox = Sandbox::new();
    for (tail, command) in [
        (&["project", "list", "--json"][..], "project list"),
        (&["artifact", "list", "--json"][..], "artifact list"),
        (&["conversation", "list", "--json"][..], "conversation list"),
        (&["task", "list", "--all", "--json"][..], "task list"),
        (
            &[
                "task",
                "create",
                "--builtin",
                "hivetask-rpi-lite",
                "--type",
                "task",
                "--title",
                "T",
                "--actor",
                "A",
                "--request-id",
                "r",
                "--json",
            ][..],
            "task create",
        ),
    ] {
        for prefix in [
            &["--agent-role", "queen"][..],
            &["--agent", "--agent-role", "overlord"][..],
            &["--agent-role=queen", "--agent"][..],
            &["--agent", "--agent-role="][..],
            &["--agent", "--agent-role", "drone"][..],
            &["--agent", "--agent", "--agent"][..],
            &["--agent", "--agent-role", "queen", "--agent-role", "queen"][..],
            &[
                "--agent",
                "--agent-role",
                "queen",
                "--agent-role",
                "overlord",
            ][..],
        ] {
            let args: Vec<_> = prefix.iter().chain(tail).copied().collect();
            assert_json_failure(&sandbox.run(&args), &args, command, "INVALID_ARGUMENT", 2);
        }
    }

    for (input, command) in [
        (
            "--agent --agent-role queen --json task create --builtin hivetask-rpi-lite --type bad --title t --actor a --request-id r",
            "task create",
        ),
        (
            "--agent --agent-role queen task create --builtin hivetask-rpi-lite --type bad --title t --actor a --request-id r --json",
            "task create",
        ),
        (
            "--agent --agent-role queen --format json task list --help",
            "task list",
        ),
        (
            "--agent context resolve --role drone --json --help",
            "context resolve",
        ),
        (
            "workspace readiness --role queen --json --help",
            "workspace readiness",
        ),
    ] {
        let args = input.split_whitespace().collect::<Vec<_>>();
        assert_json_failure(&sandbox.run(&args), &args, command, "INVALID_ARGUMENT", 2);
    }
    for (input, command) in [
        ("task list --all --bogus", "task list"),
        ("config show --scope bad", "config show"),
        ("project list --bogus", "project list"),
        ("artifact list --bogus", "artifact list"),
        ("artifact list --kind bad", "artifact list"),
        ("conversation list --bogus", "conversation list"),
        (
            "project create --name A --name B --actor a --request-id r",
            "project create",
        ),
    ] {
        let tail = input.split_whitespace().collect::<Vec<_>>();
        for prefix in [
            &["--agent", "--agent-role", "queen"][..],
            &["--agent", "--agent"],
        ] {
            for output in [&["--json"][..], &["--format", "json"]] {
                let args = [prefix, &tail, output].concat();
                assert_json_failure(&sandbox.run(&args), &args, command, "INVALID_ARGUMENT", 2);
            }
        }
    }
    for input in [
        "--agent --agent-role=--json task list --all",
        "--agent --agent-role queen project list --bogus=--json",
        "--agent --agent task list --bogus -- --json",
        "--agent --agent-role queen task list -- --json",
        "--agent --agent-role queen task create --builtin hivetask-rpi-lite --title=--json --type bad",
    ] {
        let args = input.split_whitespace().collect::<Vec<_>>();
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }

    for (domain, action) in [("workspace", "readiness"), ("context", "resolve")] {
        for obsolete in [&["--role", "drone"][..], &["--role=queen"][..]] {
            let args = [&[domain, action][..], obsolete, &["--json"]].concat();
            assert_json_failure(
                &sandbox.run(&args),
                &args,
                &format!("{domain} {action}"),
                "INVALID_ARGUMENT",
                2,
            );
        }
    }
    assert_eq!(
        sandbox.run(&["--agent", "--agent", "--help"]).status.code(),
        Some(2)
    );

    let args = ["--agent", "conversation", "list", "--json"];
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "conversation list",
        "UNAUTHORIZED",
        6,
    );
    let args = ["--agent", "project", "list", "--bogus", "--json"];
    assert_json_failure(
        &sandbox.run(&args),
        &args,
        "project list",
        "INVALID_ARGUMENT",
        2,
    );
    for option in ["--help", "--version"] {
        assert!(sandbox.run(&["--agent", option]).status.success());
    }
    for args in [
        &["--json", "task", "list", "--all", "--agent"][..],
        &[
            "--json",
            "--agent",
            "project",
            "list",
            "--agent-role",
            "queen",
        ][..],
    ] {
        let output = sandbox.run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let failure: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(failure["error"]["code"], "INVALID_ARGUMENT");
    }
}

#[test]
fn direct_project_writes_keep_operator_review_boundaries() {
    let sandbox = Sandbox::new();
    let request = ["--actor", "fixture", "--request-id", "request", "--json"];
    for action in [
        &["create", "--name", "Fixture"][..],
        &[
            "add-task",
            "project-id",
            "task-id",
            "--area",
            "area-id",
            "--if-match",
            "project-id=p",
            "--if-match",
            "task-id=i",
        ],
    ] {
        let name = format!("project {}", action[0]);
        let command = [&["project"][..], action, &request].concat();
        let args = [
            &["--agent"][..],
            &command,
            &["--decision", "allow", "--review-id", "id"],
        ]
        .concat();
        assert_json_failure(&sandbox.run(&args), &args, &name, "UNAUTHORIZED", 6);
        for invalid in [
            &["--review-id", "orphan"][..],
            &["--issuer-ref", "orphan"],
            &["--decision", "allow"],
            &["--preview", "--evidence-file", "file"],
        ] {
            let args = [command.as_slice(), invalid].concat();
            assert_json_failure(&sandbox.run(&args), &args, &name, "INVALID_ARGUMENT", 2);
        }
    }
    for action in [
        &[
            "project",
            "set-slug",
            "id",
            "--slug",
            "slug",
            "--if-match",
            "rev",
        ][..],
        &["area", "create", "--slug", "slug", "--name", "Fixture"],
    ] {
        let args = [action, &request].concat();
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            &action[..2].join(" "),
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn agent_operation_denials_precede_target_or_data_access() {
    let sandbox = Sandbox::new();
    for (tail, command) in [
        (
            &["workspace", "stop", "--workspace", "unavailable"][..],
            "workspace stop",
        ),
        (&["config", "show"][..], "config show"),
        (
            &[
                "context",
                "resolve",
                "--bot",
                "unavailable",
                "--policy-root",
                "unavailable",
            ][..],
            "context resolve",
        ),
        (&["bot", "list"][..], "bot list"),
        (&["resource", "list", "--all"][..], "resource list"),
        (&["label", "list", "--all"][..], "label list"),
        (&["conversation", "list"][..], "conversation list"),
    ] {
        let args: Vec<_> = ["--json", "--agent"]
            .into_iter()
            .chain(tail.iter().copied())
            .collect();
        assert_json_failure(&sandbox.run(&args), &args, command, "UNAUTHORIZED", 6);
    }
    for (operation, options) in [
        ("claim", &["--holder", "fixture"][..]),
        (
            "note",
            &[
                "--kind",
                "progress",
                "--claim",
                "claim",
                "--file",
                "unavailable",
            ][..],
        ),
        (
            "submit",
            &[
                "--holder",
                "fixture",
                "--claim",
                "claim",
                "--stop-evidence",
                "stop",
                "--evidence",
                "result",
                "--file",
                "unavailable",
            ][..],
        ),
    ] {
        let args = [
            "--json",
            "--agent",
            "task",
            operation,
            "task",
            "--actor",
            "fixture",
            "--if-match",
            "task=rev",
            "--request-id",
            "request",
            "--decision",
            "allow",
            "--review-id",
            "unavailable",
        ]
        .into_iter()
        .chain(options.iter().copied())
        .collect::<Vec<_>>();
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            &format!("task {operation}"),
            "UNAUTHORIZED",
            6,
        );
    }
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[test]
fn sync_subcommands_parse_and_deny_agents_before_access() {
    let sandbox = Sandbox::new();
    for leaf in [
        "enroll", "status", "catch-up", "preview", "offer", "receive", "activate", "cancel", "view",
    ] {
        let output = sandbox.run(&["--json", "sync", leaf, "--help"]);
        assert!(output.status.success(), "{leaf}: {output:?}");
    }
    let args = [
        "--json",
        "--agent",
        "sync",
        "status",
        "--workspace-id",
        "unavailable",
        "--remote",
    ];
    assert_json_failure(&sandbox.run(&args), &args, "sync status", "UNAUTHORIZED", 6);
    sandbox.assert_empty();
}

#[cfg(target_os = "linux")]
#[test]
fn sync_rejects_work_root_overrides() {
    let sandbox = Sandbox::new();
    for args in [
        [
            "--json",
            "--work-root",
            "other",
            "sync",
            "status",
            "--workspace-id",
            "unavailable",
        ],
        [
            "--json",
            "sync",
            "status",
            "--workspace-id",
            "unavailable",
            "--work-root",
            "other",
        ],
    ] {
        assert_json_failure(
            &sandbox.run(&args),
            &args,
            "sync status",
            "INVALID_ARGUMENT",
            2,
        );
    }
    sandbox.assert_empty();
}

#[test]
fn agents_discover_only_their_commands_and_review_inputs() {
    let sandbox = Sandbox::new();
    let help = |path: &[&str]| {
        let output = sandbox.run(&[&["--agent"][..], path, &["--help"]].concat());
        assert!(output.status.success(), "{path:?} {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let listed = |text: &str, name: &str| {
        text.lines()
            .any(|line| line.split_whitespace().next() == Some(name))
    };
    let root = help(&[]);
    for retired in ["--agent-role", "Queen", "Overlord", "Drone"] {
        assert!(!root.contains(retired), "{root}");
    }
    for name in [
        "area",
        "artifact",
        "context",
        "directive",
        "task",
        "label",
        "project",
        "resource",
        "draft",
    ] {
        assert!(listed(&root, name), "{root}");
    }
    for name in ["operation", "validate", "workspace"] {
        assert!(listed(&root, name), "{root}");
    }
    for name in [
        "backup",
        "bot",
        "config",
        "conversation",
        "dev",
        "issue",
        "sync",
        "upgrade",
    ] {
        assert!(!listed(&root, name), "{root}");
    }
    let task = help(&["task"]);
    for name in ["list", "ready", "show", "blocked"] {
        assert!(listed(&task, name), "{task}");
    }
    for name in [
        "create",
        "claim",
        "note",
        "release",
        "submit",
        "accept",
        "request-changes",
        "add-dependency",
    ] {
        assert!(listed(&task, name), "{task}");
    }
    for domain in ["area", "project"] {
        let page = help(&[domain]);
        assert!(listed(&page, "create"), "{page}");
    }
    assert!(help(&["draft", "apply"]).contains("--item <REQUEST_UUID[=EVIDENCE_FILE]>"));
    for action in ["new", "edit"] {
        let page = help(&["draft", action]);
        assert!(page.contains("task:") && !page.contains("issue:"), "{page}");
    }
    for path in [["context", "resolve"], ["operation", "show"]] {
        let page = help(&path);
        assert!(
            page.contains("--task") && !page.contains("--issue"),
            "{page}"
        );
    }
    for action in ["release", "submit"] {
        let page = help(&["task", action]);
        assert!(
            page.contains("--stop-source-ref") && page.contains("--stopped-at"),
            "{page}"
        );
    }
    let edit = help(&["artifact", "update"]);
    assert!(
        !edit.contains("--decision") && !edit.contains("--review-id"),
        "{edit}"
    );
    assert!(
        edit.contains("--preview") && edit.contains("--evidence-file"),
        "{edit}"
    );
    for action in ["request-changes", "accept"] {
        let page = help(&["task", action]);
        assert!(
            page.contains("--reviewer-ref") && page.contains("--reviewed-at"),
            "{page}"
        );
        assert!(!page.contains("--decision"), "{page}");
    }
    let page = help(&["workspace"]);
    assert!(listed(&page, "doctor") && listed(&page, "status"), "{page}");
    for action in [
        "init",
        "stop",
        "start",
        "recover",
        "readiness",
        "migrate-project-slugs",
        "migrate-task-schemas",
        "migrate-task-artifacts",
    ] {
        assert!(!listed(&page, action), "{page}");
    }
    let context = help(&["context", "resolve"]);
    assert!(
        !context.contains("--bot") && !context.contains("--role"),
        "{context}"
    );
    assert!(help(&["workspace", "stop"]).contains("unavailable"));
    assert!(!help(&["resource", "list"]).contains("--all"));
    assert!(!help(&["label", "list"]).contains("--all"));
    sandbox.assert_empty();
}

#[test]
fn agents_cannot_self_authorize_or_skip_reviewed_recovery() {
    let sandbox = Sandbox::new();
    for (command, code, exit) in [
        (
            "workspace migrate-task-artifacts --workspace unavailable",
            "UNAUTHORIZED",
            6,
        ),
        (
            "workspace migrate-task-schemas --workspace unavailable",
            "UNAUTHORIZED",
            6,
        ),
        (
            "area create --name test --slug test --actor a --request-id r --decision allow --review-id id",
            "UNAUTHORIZED",
            6,
        ),
        (
            "task accept i --submission s --approval a --file f --if-match i=r --actor a --request-id r --decision allow --review-id id",
            "UNAUTHORIZED",
            6,
        ),
        (
            "task recover i --holder h --claim c --stop-evidence e --reason r --if-match i=v --actor a --request-id r",
            "INVALID_ARGUMENT",
            2,
        ),
        (
            "project set-slug i --slug slug --if-match rev --actor a --request-id r",
            "INVALID_ARGUMENT",
            2,
        ),
        (
            "context resolve --role drone --policy-root unavailable",
            "INVALID_ARGUMENT",
            2,
        ),
    ] {
        let tail = command.split_whitespace().collect::<Vec<_>>();
        let args = [&["--agent"][..], &tail, &["--json"]].concat();
        assert_json_failure(&sandbox.run(&args), &args, &tail[..2].join(" "), code, exit);
    }
    sandbox.assert_empty();
}

#[cfg(unix)]
#[path = "cli/task_schema.rs"]
mod task_schema;
