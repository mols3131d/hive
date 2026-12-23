#![cfg(target_os = "linux")]

use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::process::Command;

#[test]
#[ignore = "requires pinned Dolt and native Git"]
fn failed_import_response_reports_the_published_copy() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path();
    let dolt = PathBuf::from(std::env::var_os("HIVE_DOLT_BIN").unwrap());
    assert!(dolt.is_absolute());
    let path = std::env::join_paths(
        std::iter::once(dolt.parent().unwrap().to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let hive = |dev: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hive"));
        command
            .env_clear()
            .current_dir(home)
            .env("HOME", home)
            .env("PATH", &path)
            .arg("--json");
        if dev {
            command.env("HIVE_DEV", "1");
        }
        command
    };
    let success = |command: &mut Command| {
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    fs::create_dir(home.join("source")).unwrap();
    let initialized = success(hive(false).args([
        "workspace",
        "init",
        "--target",
        "source",
        "--register-runtime",
    ]));
    success(hive(false).args([
        "backup",
        "create",
        "--workspace",
        "source",
        "--destination",
        "snapshot",
    ]));

    let copy = ".local/share/hive-dev/v2/copy";
    fs::create_dir_all(home.join(copy).parent().unwrap()).unwrap();
    let output = hive(true)
        .args(["dev", "import", "--source", "snapshot", "--target", copy])
        .stdout(OpenOptions::new().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let status = success(hive(true).args(["workspace", "status", "--workspace", copy]));
    let source = success(hive(false).args(["workspace", "status", "--workspace", "source"]));
    assert_eq!(status["data"]["development"], true);
    assert!(source["data"].get("development").is_none());
    assert_eq!(status["data"]["active_root"], "matched");
    assert_eq!(
        status["data"]["workspace_id"],
        initialized["data"]["workspace_id"]
    );
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(message.contains("published"), "{message:?}");
    assert!(message.contains("success response could not be written"));
    assert!(message.contains("workspace status"));
}
