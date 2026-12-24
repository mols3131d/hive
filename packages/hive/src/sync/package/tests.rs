use std::fs::{self, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::process::Command;

use serde_json::{Value, json};

use super::*;
use crate::dolt::DOLT_VERSION;

const WORKSPACE: &str = "01900000-0000-7000-8000-000000000001";
const BOT: &str = "01900000-0000-7000-8000-000000000002";
const SNAPSHOT: &str = "01900000-0000-7000-8000-000000000003";

fn temporary() -> TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn backup(include: bool) -> (TempDir, Value) {
    let dir = temporary();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().unwrap())
            .unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
        json!({"path": name, "bytes": bytes.len(), "sha256": digest(bytes)})
    };
    let mut manifest = json!({
        "format_version": if include {2} else {1},
        "workspace_id": WORKSPACE, "storage_schema_version": 1,
        "dolt_version": DOLT_VERSION, "dolt_commit": "a".repeat(32),
        "asset_git_commit": "b".repeat(40), "policy_revision": "c".repeat(40),
        "created_at_unix_seconds": 1, "consistency_state": "verified_stopped_committed",
        "conversations_included": include,
        "files": [
            write("assets.bundle", b"\0synthetic\n"),
            write("dolt/manifest", b"synthetic"),
            write(&format!("dolt/{}.darc", "d".repeat(32)), &[0x80; 8192])
        ]
    });
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.path().join("dolt/oldgen"))
        .unwrap();
    if include {
        let mut entry = write(
            &format!("conversations/bots/{BOT}/{SNAPSHOT}.md"),
            b"private synthetic bytes",
        );
        entry["workspace_id"] = json!(WORKSPACE);
        entry["bot_id"] = json!(BOT);
        entry["bot_slug"] = json!("synthetic");
        entry["conversation_id"] = json!(SNAPSHOT);
        manifest["conversations"] = json!({"files": [entry]});
    }
    write(
        "manifest.json",
        &serde_json::to_vec_pretty(&manifest).unwrap(),
    );
    (dir, manifest)
}

#[test]
fn archive_preserves_exact_bytes_and_empty_directories() {
    for include in [false, true] {
        let (dir, _) = backup(include);
        let mut data = Vec::new();
        archive::pack(dir.path(), &mut data).unwrap();
        let stage = archive::unpack(&data).unwrap();
        assert!(stage.path().join("dolt/oldgen").is_dir());
        assert_eq!(stage.path().join("conversations").exists(), include);
        let mut second = Vec::new();
        archive::pack(stage.path(), &mut second).unwrap();
        assert_eq!(data, second);
        assert!(archive::unpack(&data[..data.len() - 1]).is_err());
        data.push(0);
        assert!(archive::unpack(&data).is_err());
        data.pop();
        *data.last_mut().unwrap() ^= 1;
        assert!(archive::unpack(&data).is_err());
    }
}

#[test]
fn rejects_links_unsafe_modes_unlisted_data_and_missing_payload() {
    let (dir, _) = backup(false);
    let root = dir.path();
    let refused = || assert!(archive::pack(root, &mut Vec::new()).is_err());
    let bundle = root.join("assets.bundle");
    fs::set_permissions(&bundle, Permissions::from_mode(0o644)).unwrap();
    refused();
    fs::set_permissions(&bundle, Permissions::from_mode(0o600)).unwrap();
    let other = temporary();
    let link = other.path().join("copy");
    fs::hard_link(&bundle, &link).unwrap();
    refused();
    fs::remove_file(link).unwrap();
    fs::create_dir(root.join("conversations")).unwrap();
    refused();
    fs::remove_dir(root.join("conversations")).unwrap();
    fs::remove_dir(root.join("dolt/oldgen")).unwrap();
    refused();
    symlink(other.path(), root.join("dolt/oldgen")).unwrap();
    refused();
    let (dir, _) = backup(false);
    let bundle = dir.path().join("assets.bundle");
    fs::remove_file(&bundle).unwrap();
    symlink(dir.path().join("dolt/manifest"), bundle).unwrap();
    assert!(archive::pack(dir.path(), &mut Vec::new()).is_err());
}

#[test]
fn hostile_manifest_cannot_select_paths_modes_or_excessive_expansion() {
    let (dir, original) = backup(true);
    let mut data = Vec::new();
    archive::pack(dir.path(), &mut data).unwrap();
    let payload = &data[4 + fs::metadata(dir.path().join("manifest.json"))
        .unwrap()
        .len() as usize..];
    let refused = |manifest: &Value| {
        let body = serde_json::to_vec(manifest).unwrap();
        let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
        bytes.extend(body);
        bytes.extend(payload);
        assert!(archive::unpack(&bytes).is_err());
    };
    for name in [
        "/absolute",
        "../outside",
        "dolt/../outside",
        "dolt//manifest",
        "dolt/LOCK",
        "dolt\\manifest",
        "dolt/manifest\0",
    ] {
        let mut manifest = original.clone();
        manifest["files"][2]["path"] = json!(name);
        refused(&manifest);
    }
    for (pointer, value) in [
        ("/files/2/path", json!("assets.bundle")),
        ("/files/0/bytes", json!(u64::MAX)),
        ("/files/1/sha256", json!("0".repeat(64))),
        ("/conversations/files/0/workspace_id", json!(BOT)),
        ("/conversations/files/0/path", json!("../private")),
        ("/conversations_included", json!(false)),
        ("/format_version", json!(3)),
        ("/dolt_commit", json!("unknown")),
    ] {
        let mut manifest = original.clone();
        *manifest.pointer_mut(pointer).unwrap() = value;
        refused(&manifest);
    }
    let mut manifest = original;
    manifest["files"][1]["mode"] = json!(0o777);
    refused(&manifest);
    assert!(archive::unpack(&u32::MAX.to_be_bytes()).is_err());
}

fn generate(home: &Path, uid: &str) -> String {
    let run = |args: &[&str]| {
        let out = Command::new("gpg")
            .env_clear()
            .env("GNUPGHOME", home)
            .args([
                "--no-options",
                "--status-fd",
                "1",
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let created = run(&["--quick-gen-key", uid, "ed25519", "sign", "0"]);
    let key = created
        .lines()
        .find_map(|line| line.strip_prefix("[GNUPG:] KEY_CREATED P "))
        .unwrap();
    run(&["--quick-add-key", key, "cv25519", "encrypt", "0"]);
    key.to_owned()
}

pub(in crate::sync) fn isolated_keys() -> Option<[String; 3]> {
    isolated_keys_with(|_, _| {})
}

pub(in crate::sync) fn isolated_keys_with(
    prepare: impl FnOnce(&Path, &mut Command),
) -> Option<[String; 3]> {
    // Isolate GNUPGHOME in a child, never mutate the test runner's environment.
    // Give it all three secret keys so decryptability alone proves nothing.
    let Ok(keys) = std::env::var("HIVE_TEST_PACKAGE_KEYS") else {
        let home = temporary();
        let keys =
            ["Synthetic A", "Synthetic B", "Synthetic C"].map(|uid| generate(home.path(), uid));
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .env_clear()
            .env("GNUPGHOME", home.path())
            .env("HIVE_TEST_PACKAGE_KEYS", keys.join(" "));
        prepare(home.path(), &mut child);
        let result = child
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .output()
            .unwrap();
        Command::new("gpgconf")
            .env_clear()
            .env("GNUPGHOME", home.path())
            .args(["--kill", "gpg-agent"])
            .status()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(
            String::from_utf8(result.stdout)
                .unwrap()
                .contains("1 passed")
        );
        return None;
    };
    let keys = keys
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    Some(keys)
}

#[test]
fn signed_package_and_control_require_exact_keys_and_context() {
    let Some(keys) = isolated_keys() else {
        return;
    };
    let [a, b, c] = keys.each_ref().map(String::as_str);
    check_keys(a, b).unwrap();
    assert!(check_keys(a, a).is_err());
    assert!(check_keys(a, &b[24..]).is_err());
    let control = b"offer generation 1";
    let signature = sign(control, a).unwrap();
    verify(control, &signature, a).unwrap();
    assert!(verify(control, &signature, b).is_err());
    assert!(verify(b"cancel generation 1", &signature, a).is_err());
    let (dir, _) = backup(true);
    let mut data = seal(dir.path(), control, a, b).unwrap();
    assert!(
        open(&data, control, a, b)
            .unwrap()
            .path()
            .join("dolt/oldgen")
            .is_dir()
    );
    assert!(open(&data, b"offer generation 2", a, b).is_err());
    assert!(gpg::decrypt(&data, c, b).is_err());
    assert!(gpg::decrypt(&data, a, c).is_err());
    assert!(open(&data[..data.len() - 1], control, a, b).is_err());
    *data.last_mut().unwrap() ^= 1;
    assert!(open(&data, control, a, b).is_err());
}
