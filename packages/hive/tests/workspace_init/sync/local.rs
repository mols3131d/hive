use super::*;

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn receive_rejects_unselectable_targets_before_any_remote_request() {
    use std::os::unix::ffi::OsStrExt;

    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    b.enroll(&a, ISSUE, None);
    let root = &b.device.fixture;
    let current = root.dir("current");
    let linked = root.0.join("linked");
    symlink(&current, &linked).unwrap();
    let empty = root.dir("empty\n");
    let registration = registration(&b, ISSUE);
    let initial = fs::read(&registration).unwrap();
    let other_run = root
        .0
        .join(format!("state/hive/workspaces/{AREA}/run-{REQUEST}"));
    fs::create_dir_all(&other_run).unwrap();
    let dev_run = root
        .0
        .join(format!("state/hive-dev/workspaces/{AREA}/run-{REQUEST}"));
    fs::create_dir_all(&dev_run).unwrap();
    let protected = root.dir("protected");
    fs::set_permissions(&protected, fs::Permissions::from_mode(0o555)).unwrap();
    let gh = root.0.join("bin/gh");
    fs::write(gh, "#!/bin/sh\n: > \"$FAKE_GH_DIR/contacted\"\nexit 1\n").unwrap();
    let mut targets = vec![
        empty.clone(),
        current.clone(),
        root.0.join("control\u{7f}"),
        root.0.join(std::ffi::OsStr::from_bytes(b"invalid\xff")),
        root.0.join("protocol://child"),
        root.0.join("current/../elsewhere"),
        linked,
        root.0.join(format!("state/hive/workspaces/{ISSUE}/target")),
        other_run.join("incoming"),
        dev_run.join("incoming"),
    ];
    // A privileged runner may still write into a 0555 directory.
    if rustix::fs::accessat(
        rustix::fs::CWD,
        &protected,
        rustix::fs::Access::WRITE_OK,
        rustix::fs::AtFlags::EACCESS,
    )
    .is_err()
    {
        targets.push(protected.join("incoming"));
    }
    for target in targets {
        let output = b
            .command(&b.device.binary)
            .current_dir(&current)
            .args([
                "--json",
                "sync",
                "receive",
                "--workspace-id",
                ISSUE,
                "--transfer-id",
                REQUEST,
                "--include-conversations",
                "--target",
            ])
            .arg(&target)
            .output()
            .unwrap();
        assert!(!host.0.join("contacted").exists(), "{target:?}");
        let error = response(output, 2);
        if target == current || target == empty {
            assert_eq!(error["error"]["code"], "INVALID_CONFIG");
        }
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&current).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&dev_run).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&other_run).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&protected).unwrap().count(), 0);
        assert_eq!(fs::read(&registration).unwrap(), initial);
    }
    assert_eq!(b.sync(ISSUE, "status", &[], 0)["phase"], "waiting");
}

// Pause the selected CLI on one host request, before the synthetic gh takes
// its own lock. Other CLI invocations remain free to finish a local transition.
fn pause_host(installation: &Installation) {
    let gh = installation.device.fixture.0.join("bin/gh");
    fs::rename(&gh, gh.with_file_name("gh-fixture")).unwrap();
    fs::write(
        &gh,
        r#"#!/usr/bin/python3
import os
import sys
import time
from pathlib import Path

if os.getenv("PAUSE_WHEN") and Path(os.environ["PAUSE_WHEN"]).exists():
    gate = Path(os.environ["PAUSE_DIR"])
    (gate / "paused").touch()
    deadline = time.monotonic() + 180
    while not (gate / "resume").exists():
        if time.monotonic() > deadline or not gate.exists():
            sys.exit(1)
        time.sleep(0.02)
fixture = sys.argv[0] + "-fixture"
os.execv(fixture, [fixture, *sys.argv[1:]])
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
}

fn while_paused(
    installation: &Installation,
    args: &[&str],
    when: &Path,
    change: impl FnOnce(),
) -> Output {
    let gate = Fixture::new();
    let paused = gate.0.join("paused");
    let resume = gate.0.join("resume");
    let mut child = installation
        .command(&installation.device.binary)
        .args(["--json", "sync"])
        .args(args)
        .env("PAUSE_WHEN", when)
        .env("PAUSE_DIR", &gate.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !paused.exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "CLI exited before host request"
        );
        assert!(start.elapsed() < Duration::from_secs(120));
        thread::sleep(Duration::from_millis(20));
    }
    change();
    fs::write(&resume, "").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn receive_preserves_the_winner_and_releases_locks_during_host_requests() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("source-root");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = [
        "--stop-evidence",
        "synthetic-stop",
        "--include-conversations",
    ];
    let preview = a.sync(&id, "preview", &scope, 0);
    let offer = a.sync(
        &id,
        "offer",
        &[&scope[..], &["--approve", text(&preview["approval"])]].concat(),
        0,
    );
    let tx = text(&offer["transfer_id"]);
    let late = b.device.fixture.dir("late");
    let original = fs::metadata(&late).unwrap().ino();
    let winner = b.device.fixture.dir("winner");
    let raw = format!("{}//./", path(&winner));
    pause_host(&b);
    let args = [
        "receive",
        "--workspace-id",
        &id,
        "--transfer-id",
        tx,
        "--include-conversations",
        "--target",
    ];
    let output = while_paused(&b, &[&args[..], &[path(&late)]].concat(), &late, || {
        // The first path preflight has returned before the remote request.
        fs::File::open(&late).unwrap().try_lock().unwrap();
        // The second host check runs after publication and before registration.
        let winner_output = while_paused(
            &b,
            &[&args[..], &[&raw]].concat(),
            &winner.join("db"),
            || {
                fs::File::open(&winner).unwrap().try_lock().unwrap();
                assert_eq!(b.sync(&id, "status", &[], 0)["phase"], "waiting");
            },
        );
        let received = response(winner_output, 0)["data"].clone();
        assert_eq!(received["snapshot"], preview["snapshot"]);
        assert_eq!(received["root"], raw);
    });
    assert_eq!(response(output, 7)["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert_eq!(fs::metadata(&late).unwrap().ino(), original);
    assert_eq!(fs::read_dir(&late).unwrap().count(), 0);
    let status = b.sync(&id, "status", &[], 0);
    assert_eq!(status["phase"], "received");
    assert_eq!(status["root"], raw);
    assert_eq!(status["active"], false);
    a.blocked(&source);
    b.blocked(&winner);
}

fn seed_projects(device: &Device, root: &Path, count: usize) {
    for chunk in (0..count).collect::<Vec<_>>().chunks(500) {
        let values = chunk
            .iter()
            .map(|n| {
                format!("('01900000-0000-7000-8000-{n:012x}', 'Project {n}', 'active', '{REV}')")
            })
            .collect::<Vec<_>>()
            .join(",");
        device.sql(root, &format!(
            "INSERT INTO projects (id, name, status, revision) VALUES {values};
             CALL DOLT_COMMIT('-am', 'Seed Projects', '--author', 'Synthetic <fixture@example.invalid>');"
        ));
    }
}

fn registration(installation: &Installation, id: &str) -> PathBuf {
    installation
        .device
        .fixture
        .0
        .join(format!("state/hive/workspaces/{id}/active-root.json"))
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn oversized_offer_leaves_the_writer_and_host_unchanged() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    let scope = ["--stop-evidence", "synthetic-stop"];
    let preview = a.sync(&id, "preview", &scope, 0);
    let before = fs::read(registration(&a, &id)).unwrap();
    seed_projects(&a.device, &source, 1106);
    let offer_args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    for (command, args) in [("preview", &scope[..]), ("offer", offer_args.as_slice())] {
        let result = a.sync_response(&id, command, args, 2);
        assert_eq!(result["error"]["code"], "CONTEXT_LIMIT");
        assert!(result.get("data").is_none_or(Value::is_null));
        assert_eq!(fs::read(registration(&a, &id)).unwrap(), before);
        assert_eq!(a.sync(&id, "status", &[], 0)["active"], true);
        assert!(!host.0.join("asset-1").exists());
        assert!(!host.0.join("state").exists());
    }
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn oversized_restore_preserves_targets_and_an_old_receive_cannot_publish_accept() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    seed_projects(&a.device, &source, 1090);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let (tx, _) = a.offer(&id);
    let state = registration(&b, &id);
    let waiting = fs::read(&state).unwrap();
    let offered = fs::read(host.0.join("state")).unwrap();
    let empty = b.device.fixture.dir("empty");
    let original = fs::metadata(&empty).unwrap().ino();
    let absent = b.device.fixture.0.join("absent");
    for target in [&empty, &absent] {
        let raw = format!("{}{}", path(target), "//./".repeat(512));
        let error = b.sync_response(&id, "receive", &["--transfer-id", &tx, "--target", &raw], 2);
        assert_eq!(error["error"]["code"], "CONTEXT_LIMIT");
        assert_eq!(fs::read(&state).unwrap(), waiting);
        assert!(!absent.exists());
        assert_eq!(fs::metadata(&empty).unwrap().ino(), original);
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
        assert!(b.device.fixture.stages().is_empty());
        assert_eq!(fs::read(host.0.join("state")).unwrap(), offered);
    }

    // Recreate a v3 registration from a client that checked only received.
    // Preserve the exact serialized access and journal field order. Adding
    // trailing slashes changes only the original spelling used for approval.
    b.sync(
        &id,
        "receive",
        &["--transfer-id", &tx, "--target", path(&empty)],
        0,
    );
    let bytes = fs::read(&state).unwrap();
    let raw = format!("{}{}", path(&empty), "/".repeat(65536 - bytes.len()));
    let legacy = with_journal(&bytes, |journal| journal.replace(path(&empty), &raw));
    assert_eq!(legacy.len(), 65536);
    fs::write(&state, &legacy).unwrap();
    let prior = b.sync(&id, "status", &["--remote"], 0);
    assert_eq!(prior["root"], raw);
    let error = b.sync_response(
        &id,
        "activate",
        &["--target", &raw, "--approve", text(&prior["approval"])],
        2,
    );
    assert_eq!(error["error"]["code"], "CONTEXT_LIMIT");
    assert_eq!(fs::read(&state).unwrap(), legacy);
    assert_eq!(fs::read(host.0.join("state")).unwrap(), offered);
    assert_eq!(
        a.sync(&id, "cancel", &["--transfer-id", &tx], 0)["active"],
        true
    );
    b.blocked(&empty);
}

// Modify only the synthetic journal while retaining the v3 envelope and
// original access serialization. Value would reorder the fields of a Copy.
fn raw_field<'a>(object: &'a str, name: &str) -> &'a str {
    let fields: std::collections::HashMap<String, &serde_json::value::RawValue> =
        serde_json::from_str(object).unwrap();
    fields[name].get()
}

fn with_journal(bytes: &[u8], change: impl FnOnce(&str) -> String) -> Vec<u8> {
    let mut record: Value = serde_json::from_slice(bytes).unwrap();
    let id = text(&record["workspace_id"]);
    let access = raw_field(std::str::from_utf8(bytes).unwrap(), "access");
    let journal = change(text(&record["journal"]));
    let checksum_input = format!("[{},{},{}]", json!(id), access, json!(journal));
    record["checksum"] = format!("{:x}", Sha256::digest(checksum_input.as_bytes())).into();
    record["journal"] = journal.into();
    serde_json::to_vec(&record).unwrap()
}

fn status_during(installation: &Installation, id: &str, change: impl FnOnce()) {
    let result = while_paused(
        installation,
        &["status", "--workspace-id", id, "--remote"],
        &installation.host,
        change,
    );
    let response = response(result, 5);
    assert_eq!(response["error"]["code"], "CONCURRENT_CHANGE");
    assert!(response.get("data").is_none_or(Value::is_null));
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn remote_status_rechecks_all_phases_after_host_requests() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    pause_host(&a);
    status_during(&a, &id, || {
        a.offer(&id);
    });
    let current = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(current["phase"], "offered");
    assert_eq!(current["active"], false);
    a.blocked(&source);

    // Replay the earlier blocked states of the exact same transaction.
    let state = registration(&a, &id);
    let offered = fs::read(&state).unwrap();
    let earlier = |name| {
        with_journal(&offered, |journal| {
            let phase = raw_field(journal, "phase");
            let offer = raw_field(raw_field(phase, "offered"), "offer");
            let body = if name == "publishing" {
                offer
            } else {
                raw_field(offer, "attempt")
            };
            journal.replace(phase, &format!(r#"{{"{name}":{body}}}"#))
        })
    };
    fs::write(&state, earlier("frozen")).unwrap();
    for next in [earlier("uploading"), earlier("publishing"), offered] {
        status_during(&a, &id, || fs::write(&state, next).unwrap());
    }

    pause_host(&b);
    let target = b.device.fixture.dir("restore");
    let tx = text(&current["transfer_id"]);
    status_during(&b, &id, || {
        b.sync(
            &id,
            "receive",
            &["--transfer-id", tx, "--target", path(&target)],
            0,
        );
    });
    let received = b.sync(&id, "status", &[], 0);
    let activate = [
        "--target",
        path(&target),
        "--approve",
        text(&received["approval"]),
    ];
    status_during(&b, &id, || {
        fs::write(host.0.join("stale"), "").unwrap();
        b.sync(&id, "activate", &activate, 8);
        fs::remove_file(host.0.join("stale")).unwrap();
    });
    assert_eq!(b.sync(&id, "status", &[], 0)["phase"], "accepting");
    status_during(&b, &id, || {
        assert_eq!(b.sync(&id, "activate", &activate, 0)["active"], true);
    });
    status_during(&a, &id, || {
        assert_eq!(a.sync(&id, "catch-up", &[], 0)["phase"], "waiting");
    });
    let waiting = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(waiting["active"], false);
    assert!(waiting.get("approval").is_none());
    assert!(waiting.get("snapshot").is_none());
    a.blocked(&source);
}
