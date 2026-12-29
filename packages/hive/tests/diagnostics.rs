//! Paired subprocess tests with no live configuration, server or credentials.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

const WORKSPACE: &str = "01900000-0000-7000-8000-000000000001";
const PRIVATE: &str = "synthetic-private-canary";

fn hive(home: &Path) -> Command {
    let mut command = Command::new(
        std::env::var_os("HIVE_RUNTIME_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_hive").into()),
    );
    command
        .env_clear()
        .env("HOME", home)
        .env("HIVE_DOLT_PASSWORD", PRIVATE)
        .env("UNRELATED_ENV", PRIVATE)
        .current_dir(home);
    command
}

fn paired(home: &Path, args: &[&str], exit: i32, stage: &str) -> (Value, Value) {
    let invoke = |enabled| {
        let mut command = hive(home);
        if enabled {
            command.env("HIVE_DIAGNOSTICS", "1");
        }
        command.arg("--json").args(args).output().unwrap()
    };
    let plain = invoke(false);
    let traced = invoke(true);
    assert_eq!(plain.status.code(), Some(exit));
    assert_eq!(traced.status, plain.status);
    assert_eq!(traced.stdout, plain.stdout);
    assert!(plain.stderr.is_empty());
    let response: Value = serde_json::from_slice(&traced.stdout).unwrap();
    assert_eq!(response["schema_version"], 2);
    assert_eq!(response["ok"], exit == 0);

    let stderr = String::from_utf8(traced.stderr).unwrap();
    assert_eq!(stderr.lines().count(), 1);
    assert!(stderr.ends_with('\n') && stderr.len() <= 4096);
    for private in [
        PRIVATE,
        WORKSPACE,
        home.to_str().unwrap(),
        "HIVE_DOLT_PASSWORD",
    ] {
        assert!(!stderr.contains(private));
    }
    let event: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(event["event"], "hive.diagnostic");
    assert_eq!(event["version"], 1);
    let id = event["invocation_id"].as_str().unwrap();
    assert_eq!(id.len(), 16);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(event.get("command"), response.get("command"));
    assert_eq!(event["response_written"], true);
    assert_eq!(event["stage"], stage);
    let timings = event["stages"].as_array().unwrap();
    assert_eq!(timings.first().unwrap()["stage"], "parse");
    assert_eq!(timings.last().unwrap()["stage"], stage);
    let total: u64 = timings
        .iter()
        .map(|t| t["elapsed_us"].as_u64().unwrap())
        .sum();
    assert_eq!(event["elapsed_us"], total);
    assert_eq!(
        event["outcome"],
        match exit {
            0 => "success",
            8 => "uncertain",
            _ => "failure",
        }
    );
    if exit == 0 {
        assert!(event.get("error_code").is_none() && event.get("next_step").is_none());
    } else {
        assert_eq!(event["error_code"], response["error"]["code"]);
        assert!(!event["next_step"].as_str().unwrap().is_empty());
    }
    (response, event)
}

#[test]
fn configuration_and_denial_preserve_the_envelope_and_files() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let workspace = root.join(PRIVATE);
    fs::create_dir(&workspace).unwrap();
    let marker = workspace.join("hive-workspace.yml");
    let args = [
        "config",
        "show",
        "--scope",
        "workspace",
        "--workspace",
        PRIVATE,
    ];
    let config = format!(
        "version: 2\nworkspace_id: {WORKSPACE}\nschema_version: 1\npolicy_revision: {}\n",
        "a".repeat(40)
    );
    fs::write(&marker, &config).unwrap();
    let (success, event) = paired(root, &args, 0, "configuration");
    assert!(success.to_string().contains(PRIVATE));
    assert_eq!(event["caller"], "operator");
    assert_eq!(fs::read_to_string(&marker).unwrap(), config);

    let invalid = format!("{config}{PRIVATE}: {PRIVATE}\n");
    fs::write(&marker, &invalid).unwrap();
    let (_, failure) = paired(root, &args, 2, "configuration");
    assert_eq!(failure["error_code"], "INVALID_CONFIG");
    assert_ne!(event["invocation_id"], failure["invocation_id"]);
    let (_, denied) = paired(
        root,
        &[
            "--agent",
            "--workspace",
            PRIVATE,
            "task",
            "create",
            "--builtin",
            "hivetask-rpi-lite",
            "--type",
            "task",
            "--title",
            PRIVATE,
            "--actor",
            PRIVATE,
            "--request-id",
            PRIVATE,
            "--decision",
            "allow",
            "--review-id",
            PRIVATE,
        ],
        6,
        "authorization",
    );
    assert_eq!(denied["caller"], "agent");
    assert_eq!(denied["error_code"], "UNAUTHORIZED");
    assert_eq!(denied["stages"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(&marker).unwrap(), invalid);
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(fs::read_dir(workspace).unwrap().count(), 1);
}

#[test]
fn status_and_inconclusive_recovery_preserve_pending_evidence() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let workspace = root.join(PRIVATE);
    fs::create_dir(&workspace).unwrap();
    fs::write(
        workspace.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {WORKSPACE}\nschema_version: 1\npolicy_revision: {}\n",
            "a".repeat(40)
        ),
    )
    .unwrap();
    let state = root.join(".local/state/hive/workspaces").join(WORKSPACE);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .unwrap();
    let registration =
        json!({"version": 2, "workspace_id": WORKSPACE, "workspace_root": workspace}).to_string();
    for (name, bytes) in [
        ("lock", ""),
        ("active-root.json", registration.as_str()),
        ("pending-request.json", PRIVATE),
    ] {
        let file = state.join(name);
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let (status, event) = paired(
        root,
        &["--workspace", PRIVATE, "workspace", "status"],
        0,
        "runtime",
    );
    assert_eq!(status["data"]["state"], "recovery_required");
    assert_eq!(event["pending_observed"], true);
    let (_, event) = paired(
        root,
        &[
            "--workspace",
            PRIVATE,
            "workspace",
            "recover",
            "--dolt-bin",
            "/synthetic/not-run",
        ],
        8,
        "recovery",
    );
    assert_eq!(event["error_code"], "COMMIT_UNCERTAIN");
    assert!(
        event["next_step"]
            .as_str()
            .unwrap()
            .contains("Do not retry")
    );
    assert!(event.get("receipts").is_none() && event.get("recoveries").is_none());
    assert_eq!(
        fs::read_to_string(state.join("pending-request.json")).unwrap(),
        PRIVATE
    );
    assert_eq!(
        fs::read_to_string(state.join("active-root.json")).unwrap(),
        registration
    );
    assert_eq!(fs::read_dir(state).unwrap().count(), 3);
}

#[test]
fn only_explicit_opt_in_adds_to_stderr_and_logging_failure_is_harmless() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let (_, event) = paired(root, &[PRIVATE], 2, "parse");
    assert!(event.get("caller").is_none() && event.get("command").is_none());
    for value in ["", "0", "true", PRIVATE] {
        let output = hive(root)
            .env("HIVE_DIAGNOSTICS", value)
            .args(["--json", PRIVATE])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.is_empty());
    }
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let output = hive(root)
        .env("HIVE_DIAGNOSTICS", "1")
        .args(["--json", PRIVATE])
        .stderr(full())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "INVALID_ARGUMENT");
    let output = hive(root)
        .env("HIVE_DIAGNOSTICS", "1")
        .args(["--json", PRIVATE])
        .stdout(full())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let event: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(event["response_written"], false);
    assert_eq!(event["error_code"], "INVALID_ARGUMENT");
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}
