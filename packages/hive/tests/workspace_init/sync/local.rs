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
    let gh = root.0.join("bin/gh");
    fs::write(gh, "#!/bin/sh\n: > \"$FAKE_GH_DIR/contacted\"\nexit 1\n").unwrap();
    for target in [
        empty.clone(),
        current.clone(),
        root.0.join("control\u{7f}"),
        root.0.join(std::ffi::OsStr::from_bytes(b"invalid\xff")),
        root.0.join("protocol://child"),
        root.0.join("current/../elsewhere"),
        linked,
        root.0.join(format!("state/hive/workspaces/{ISSUE}/target")),
    ] {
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
