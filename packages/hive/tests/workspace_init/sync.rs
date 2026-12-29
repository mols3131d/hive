//! Installed Linux CLI, two independent state directories, real GnuPG and
//! Dolt. Only the synthetic gh fixture has access to the shared host state.
use super::*;
use first_ready::Request;
use project_slug::{init, with_running};

#[path = "sync/local.rs"]
mod local;
#[path = "sync/view.rs"]
mod view;

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn events(host: &Path, event: &str) -> usize {
    fs::read_to_string(host.join("events"))
        .unwrap()
        .lines()
        .filter(|line| *line == event)
        .count()
}

struct Installation {
    device: Device,
    host: PathBuf,
    fingerprint: String,
}

impl Installation {
    fn new(name: &str, host: &Path) -> Self {
        let device = Device::new(name);
        let bin = device.fixture.0.join("bin");
        symlink("/usr/bin/gpg", bin.join("gpg")).unwrap();
        let gh = bin.join("gh");
        fs::write(&gh, include_bytes!("../../src/sync/github/fake_gh.py")).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        let mut installation = Self {
            device,
            host: host.to_owned(),
            fingerprint: String::new(),
        };
        installation.gpg(&["--quick-gen-key", name, "ed25519", "sign", "0"]);
        let listing =
            String::from_utf8(installation.gpg(&["--with-colons", "--list-secret-keys"])).unwrap();
        let fingerprint = listing
            .lines()
            .find(|line| line.starts_with("fpr:"))
            .unwrap()
            .split(':')
            .nth(9)
            .unwrap();
        installation.gpg(&["--quick-add-key", fingerprint, "cv25519", "encrypt", "0"]);
        installation.fingerprint = fingerprint.to_owned();
        installation
    }

    fn command(&self, program: &Path) -> Command {
        let d = &self.device;
        let mut command = d.command(program, &d.repo);
        command
            .env("GNUPGHOME", d.fixture.0.join("home"))
            .env("FAKE_GH_DIR", &self.host);
        command
    }

    fn gpg(&self, args: &[&str]) -> Vec<u8> {
        checked(
            self.command(Path::new("/usr/bin/gpg"))
                .args(["--batch", "--pinentry-mode", "loopback", "--passphrase", ""])
                .args(args),
        )
    }

    fn sync(&self, id: &str, op: &str, args: &[&str], exit: i32) -> Value {
        self.sync_response(id, op, args, exit)["data"].clone()
    }

    fn sync_response(&self, id: &str, op: &str, args: &[&str], exit: i32) -> Value {
        let result = self
            .command(&self.device.binary)
            .args(["--json", "sync", op, "--workspace-id", id])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(exit), "{op}: {result:?}");
        response(result, exit)
    }

    fn enroll(&self, peer: &Self, id: &str, source: Option<&Path>) {
        let public = self.device.fixture.0.join("public");
        fs::write(&public, peer.gpg(&["--export", &peer.fingerprint])).unwrap();
        self.gpg(&["--import", path(&public)]);
        let (role, a, b) = if source.is_some() {
            ("source", self, peer)
        } else {
            ("receiver", peer, self)
        };
        let mut args = vec![
            "--device",
            role,
            "--repo",
            "example/transfer",
            "--repo-id",
            "101",
            "--node-id",
            "R_example",
            "--account",
            "example",
            "--release-id",
            "77",
            "--control-branch",
            "hive-control-test",
            "--seed",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--source-key",
            &a.fingerprint,
            "--receiver-key",
            &b.fingerprint,
            "--approve-pair",
        ];
        if let Some(root) = source {
            args.extend(["--workspace", path(root)]);
        }
        assert_eq!(
            self.sync(id, "enroll", &args, 0)["active"],
            source.is_some()
        );
    }

    fn offer(&self, id: &str) -> (String, Value) {
        let scope = ["--stop-evidence", "synthetic-stop"];
        let preview = self.sync(id, "preview", &scope, 0);
        let offer = self.sync(
            id,
            "offer",
            &[&scope[..], &["--approve", text(&preview["approval"])]].concat(),
            0,
        );
        assert_eq!(offer["phase"], "offered");
        (
            text(&offer["transfer_id"]).to_owned(),
            preview["snapshot"].clone(),
        )
    }

    fn receive(&self, id: &str, tx: &str, root: &Path, lose_reply: bool) -> Value {
        let args = ["--transfer-id", tx, "--target", path(root)];
        self.sync(
            id,
            "receive",
            &[&args[..], &["--include-conversations"]].concat(),
            7,
        );
        if lose_reply {
            // Force a real output failure after the restore and registration.
            let full = fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap();
            let status = self
                .command(&self.device.binary)
                .args(["--json", "sync", "receive", "--workspace-id", id])
                .args(args)
                .stdout(full)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(1));
        } else {
            let received = self.sync(id, "receive", &args, 0);
            assert_eq!(self.sync(id, "status", &[], 0), received);
        }
        let copy = self.sync(id, "status", &["--remote"], 0);
        assert_eq!(copy["phase"], "received");
        assert_eq!(copy["root"], path(root));
        assert_eq!(copy["remote"]["transfer_id"], tx);
        assert_eq!(copy["active"], false);
        assert!(text(&copy["next"]).contains("sync activate"));
        self.blocked(root);
        self.sync(
            id,
            "activate",
            &["--target", path(root), "--approve", "stale"],
            5,
        );
        copy
    }

    fn blocked(&self, root: &Path) {
        let d = &self.device;
        d.error(
            &d.repo,
            &[
                "workspace",
                "start",
                "--workspace",
                path(root),
                "--port",
                "17431",
                "--dolt-bin",
                path(&d.dolt),
            ],
            7,
            "AUTHORITY_UNVERIFIED",
        );
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let _ = self
            .command(Path::new("/usr/bin/gpgconf"))
            .args(["--kill", "gpg-agent"])
            .output();
    }
}

fn edit(device: &Device, root: &Path, area: &str, issue: &Value, title: &str) -> Value {
    let id = text(&issue["task_id"]);
    let expected = format!("{id}={}", text(&issue["task_revision"]));
    Request::preview(
        device,
        root,
        &[
            "task",
            "update",
            id,
            "--area",
            area,
            "--if-match",
            &expected,
            "--title",
            title,
        ],
    )
    .confirm(device)
}

fn view_args(issue: &str) -> [&str; 12] {
    [
        "--task",
        issue,
        "--timestamp",
        "2026-12-01T00:00:00Z",
        "--progress",
        "Checked",
        "--result",
        "Ready",
        "--handoff",
        "Continue",
        "--verification",
        "Passed",
    ]
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG, Python 3, loopback and Linux pidfds"]
fn installed_sync_round_trip_preserves_issue_and_excludes_old_writers() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("initial");
    let laptop = b.device.fixture.dir("other-path");
    let returned = a.device.fixture.dir("returned");
    let id = init(&a.device, &source);
    let (area, issue) = with_running(&a.device, &source, |_| {
        let write =
            |change: &[&str]| Request::preview(&a.device, &source, change).confirm(&a.device);
        let area = write(&["area", "create", "--slug", "trial", "--name", "Trial"]);
        let area_id = text(&area["result"]["area_id"]);
        let issue = write(&[
            "task",
            "create",
            "--builtin",
            "hivetask-rpi-lite",
            "--area",
            area_id,
            "--type",
            "task",
            "--title",
            "Initial title",
        ]);
        (area_id.to_owned(), issue)
    });
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    fs::write(host.0.join("lost"), "").unwrap();
    fs::write(host.0.join("large-after"), "").unwrap();
    a.sync(&id, "catch-up", &[], 7);
    let (first, expected) = a.offer(&id);
    b.sync(&id, "catch-up", &[], 7);
    a.blocked(&source);
    let incoming = b.receive(&id, &first, &laptop, true);
    assert_eq!(incoming["snapshot"], expected);
    assert_eq!(
        incoming["snapshot"]["dolt_commit"],
        issue["confirmed_commit"]
    );
    let approve = [
        "--target",
        path(&laptop),
        "--approve",
        text(&incoming["approval"]),
    ];
    fs::write(host.0.join("stale"), "").unwrap();
    b.sync(&id, "activate", &approve, 8);
    let retry = b.sync(&id, "status", &["--remote"], 0);
    assert_eq!(retry["phase"], "accepting");
    assert_eq!(retry["active"], false);
    assert_eq!(retry["snapshot"], expected);
    assert_eq!(retry["approval"], incoming["approval"]);
    b.blocked(&laptop);
    b.sync(&id, "catch-up", &[], 7);
    fs::remove_file(host.0.join("stale")).unwrap();

    // The fake host now commits acceptance but loses its response. Simulate
    // a simultaneous outage so that the CLI cannot verify it on this attempt.
    let gh = b.device.fixture.0.join("bin/gh");
    let original = gh.with_file_name("gh-fixture");
    fs::rename(&gh, &original).unwrap();
    fs::write(
        &gh,
        r#"#!/bin/sh
test ! -e "$FAKE_GH_DIR/offline" || exit 1
"$0-fixture" "$@"
code=$?
if test "$2" = graphql; then
    while read -r event; do last="$event"; done < "$FAKE_GH_DIR/events"
    if test "$last" = accept; then : > "$FAKE_GH_DIR/offline"; fi
fi
exit "$code"
"#,
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let mutations = events(&host.0, "mutation");
    b.sync(&id, "activate", &approve, 8);
    assert!(host.0.join("offline").is_file());
    assert_eq!(events(&host.0, "accept"), 1);
    assert_eq!(events(&host.0, "mutation"), mutations + 1);
    let local = b.sync(&id, "status", &[], 0);
    assert_eq!(local["phase"], "accepting");
    assert_eq!(local["active"], false);
    assert_eq!(local["snapshot"], expected);
    assert_eq!(local["approval"], incoming["approval"]);
    b.blocked(&laptop);
    fs::rename(original, gh).unwrap();
    let acknowledged = b.sync(&id, "status", &["--remote"], 0);
    assert_eq!(acknowledged["remote"]["decision"], "accepted");
    assert_eq!(acknowledged["remote"]["transfer_id"], first);
    assert_eq!(acknowledged["snapshot"], expected);
    assert_eq!(acknowledged["approval"], incoming["approval"]);
    assert!(text(&acknowledged["next"]).contains("sync activate"));
    let sender = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(sender["remote"]["decision"], "accepted");
    assert!(!text(&sender["next"]).contains("cancel"));
    assert!(text(&sender["next"]).contains("wait"));
    b.sync(&id, "catch-up", &[], 7);
    b.sync(&id, "activate", &approve, 0);
    assert_eq!(events(&host.0, "mutation"), mutations + 1);
    a.sync(&id, "cancel", &["--transfer-id", &first], 7);
    let waiting = a.sync(&id, "catch-up", &[], 0);
    assert_eq!(waiting["active"], false);
    assert_eq!(waiting["phase"], "waiting");
    assert_eq!(waiting["generation"], 1);
    a.blocked(&source);
    let updated = with_running(&b.device, &laptop, |_| {
        let args = view_args("#1");
        let before_edit = b.sync(&id, "view", &args, 0);
        let updated = edit(&b.device, &laptop, &area, &issue["result"], "Second title");
        // A private title edit changes the source revision even though the
        // reviewed text and public status stay the same.
        let refused = b.sync_response(
            &id,
            "view",
            &[&args[..], &["--approve", text(&before_edit["approval"])]].concat(),
            5,
        );
        assert_eq!(refused["error"]["code"], "STALE_REVISION");
        let preview = b.sync(&id, "view", &args, 0);
        assert_eq!(preview["parent"], before_edit["parent"]);
        assert_ne!(preview["readme"], before_edit["readme"]);
        assert_ne!(preview["approval"], before_edit["approval"]);
        assert!(!text(&preview["readme"]).contains("Second title"));
        // A second read of this same parent would yield different bytes.
        fs::write(host.0.join("alter-preview"), "").unwrap();
        let published = b.sync(
            &id,
            "view",
            &[&args[..], &["--approve", text(&preview["approval"])]].concat(),
            0,
        );
        assert_eq!(published["published"], true);
        let state: Value =
            serde_json::from_slice(&fs::read(host.0.join("state")).unwrap()).unwrap();
        let commit = text(&published["commit"]);
        assert_eq!(state["commits"][commit][2], preview["readme"]);
        assert_eq!(events(&host.0, "readme"), 1);
        updated
    });
    let (second, expected) = b.offer(&id);
    b.blocked(&laptop);
    let incoming = a.receive(&id, &second, &returned, false);
    assert_eq!(incoming["snapshot"], expected);
    assert_eq!(
        incoming["snapshot"]["dolt_commit"],
        updated["confirmed_commit"]
    );
    a.sync(
        &id,
        "activate",
        &[
            "--target",
            path(&returned),
            "--approve",
            text(&incoming["approval"]),
        ],
        0,
    );
    a.blocked(&source);
    b.blocked(&laptop);
    with_running(&a.device, &returned, |_| {
        let last = edit(
            &a.device,
            &returned,
            &area,
            &updated["result"],
            "Third title",
        );
        assert_eq!(last["result"]["task_id"], issue["result"]["task_id"]);
    });
    let history = a.device.sql(
        &returned,
        "SELECT COUNT(*) AS total FROM operation_receipts",
    );
    assert_eq!(history["rows"][0]["total"], 4);
    let (third, _) = a.offer(&id);
    a.sync(&id, "cancel", &["--transfer-id", &first], 7);
    let cancel = a.sync(&id, "cancel", &["--transfer-id", &third], 0);
    assert_eq!(cancel["active"], true);
    assert_eq!(cancel["generation"], 3);
    b.blocked(&laptop);
    with_running(&a.device, &returned, |_| {});
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn remote_status_retires_activation_advice_after_cancellation() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let (mut tx, _) = a.offer(&id);
    for phase in ["received", "accepting"] {
        let target = b.device.fixture.dir(phase);
        let incoming = b.receive(&id, &tx, &target, false);
        let args = [
            "--target",
            path(&target),
            "--approve",
            text(&incoming["approval"]),
        ];
        if phase == "accepting" {
            fs::write(host.0.join("stale"), "").unwrap();
            b.sync(&id, "activate", &args, 8);
            fs::remove_file(host.0.join("stale")).unwrap();
        }
        a.sync(&id, "cancel", &["--transfer-id", &tx], 0);
        let check = |decision: &str, remote_id: &str, next: &str| {
            let status = b.sync(&id, "status", &["--remote"], 0);
            assert_eq!(status["phase"], phase);
            assert_eq!(status["transfer_id"], tx);
            assert_eq!(status["snapshot"], incoming["snapshot"]);
            assert_eq!(status["active"], false);
            assert_eq!(status["remote"]["decision"], decision);
            assert_eq!(status["remote"]["transfer_id"], remote_id);
            assert!(status.get("approval").is_none());
            assert!(!text(&status["next"]).contains("activate"));
            assert!(text(&status["next"]).contains(next));
            b.sync(&id, "activate", &args, 7);
        };
        check("cancelled", &tx, "wait");
        let (replacement, _) = a.offer(&id);
        check("offered", &replacement, "sync receive");
        b.blocked(&target);
        tx = replacement;
    }
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn uncertain_offer_requires_remote_abort_before_reopening() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = [
        "--stop-evidence",
        "synthetic-stop",
        "--include-conversations",
    ];
    let preview = a.sync(&id, "preview", &scope, 0);
    let args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    fs::write(host.0.join("stale"), "").unwrap();
    a.sync(&id, "offer", &args, 8);
    let local = a.sync(&id, "status", &[], 0);
    assert_eq!(local["phase"], "publishing");
    let id_args = ["--transfer-id", text(&local["transfer_id"])];
    a.sync(&id, "cancel", &id_args, 8);
    a.blocked(&source);
    fs::remove_file(host.0.join("stale")).unwrap();
    fs::write(host.0.join("large-tree"), "").unwrap();
    fs::write(host.0.join("full"), "").unwrap();
    let resumed = a.sync(&id, "cancel", &id_args, 0);
    fs::remove_file(host.0.join("full")).unwrap();
    assert_eq!(resumed["generation"], 1);
    assert_eq!(resumed["active"], true);
    let remote = b.sync(&id, "status", &["--remote"], 0);
    assert_eq!(remote["remote"]["decision"], "aborted");
    assert_eq!(remote["remote"]["transfer_id"], local["transfer_id"]);
    let advanced = b.sync(&id, "catch-up", &[], 0);
    assert_eq!(advanced["active"], false);
    assert_eq!(advanced["generation"], 1);
    b.sync(&id, "catch-up", &[], 7);
    a.sync(&id, "offer", &args, 5);
    assert!(host.0.join("asset-1").exists());
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn large_tree_blocks_unproven_absence_before_freeze_but_not_offer_recovery() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = ["--stop-evidence", "synthetic-stop"];
    let preview = a.sync(&id, "preview", &scope, 0);
    let args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    // The first preflight can prove absence. The one just before freezing cannot.
    fs::write(host.0.join("grow-after-read"), "").unwrap();
    a.sync(&id, "offer", &args, 7);
    a.sync(&id, "preview", &scope, 7);
    assert_eq!(a.sync(&id, "status", &[], 0)["active"], true);
    assert!(!host.0.join("state").exists());
    assert_eq!(events(&host.0, "mutation"), 0);
    fs::remove_file(host.0.join("grow-after-read")).unwrap();
    fs::remove_file(host.0.join("large-tree")).unwrap();

    fs::write(host.0.join("large-after"), "").unwrap();
    fs::write(host.0.join("hide-published"), "").unwrap();
    a.sync(&id, "offer", &args, 8);
    let local = a.sync(&id, "status", &[], 0);
    assert_eq!(local["phase"], "publishing");
    assert_eq!(local["active"], false);
    assert_eq!(events(&host.0, "offer"), 1);
    fs::remove_file(host.0.join("hide-published")).unwrap();
    fs::write(host.0.join("full"), "").unwrap();
    fs::write(host.0.join("large-tree"), "").unwrap();
    let trees = events(&host.0, "tree");
    let tx = text(&local["transfer_id"]);
    for installation in [&a, &b] {
        let current = installation.sync(&id, "status", &["--remote"], 0);
        assert_eq!(current["remote"]["transfer_id"], tx);
        assert_eq!(current["remote"]["decision"], "offered");
        assert_eq!(current["active"], false);
    }
    let target = b.device.fixture.dir("incoming");
    b.receive(&id, tx, &target, false);
    let resumed = a.sync(&id, "cancel", &["--transfer-id", tx], 0);
    assert_eq!(resumed["active"], true);
    assert_eq!(events(&host.0, "cancel"), 1);
    assert_eq!(events(&host.0, "mutation"), 2);
    let waiting = b.sync(&id, "catch-up", &[], 0);
    assert_eq!(waiting["phase"], "waiting");
    assert_eq!(waiting["active"], false);
    assert_eq!(events(&host.0, "tree"), trees);
    b.blocked(&target);
}

// Pause one history read while the other installation can still proceed.
struct Confirmation {
    child: std::process::Child,
    gate: PathBuf,
    resume: fs::File,
}

impl Installation {
    fn hold_registration(&self, id: &str) -> fs::File {
        let state = self.device.fixture.0.join("state/hive/workspaces").join(id);
        let lock = fs::File::open(state.join("lock")).unwrap();
        lock.try_lock().unwrap();
        lock
    }

    fn pause_confirmation(&self, id: &str, op: &str, args: &[&str]) -> Confirmation {
        let gate = self.device.fixture.dir(&format!("pause-{op}"));
        self.pause_history(id, op, args, gate)
    }

    fn pause_accepted_retry(&self, id: &str, args: &[&str]) -> Confirmation {
        let gate = self.device.fixture.dir("accepted-retry");
        // CAS already ran on the previous invocation. Pause the first read
        // after loading the accepting journal, before replaying the history.
        fs::write(gate.join("read-back"), "").unwrap();
        self.pause_history(id, "activate", args, gate)
    }

    fn pause_history(&self, id: &str, op: &str, args: &[&str], gate: PathBuf) -> Confirmation {
        let resume = fs::File::create(gate.join("resume")).unwrap();
        resume.lock().unwrap();
        let mut child = self
            .command(&self.device.binary)
            .env("FAKE_GH_GATE", &gate)
            .env("HIVE_DIAGNOSTICS", "1")
            .args(["--json", "sync", op, "--workspace-id", id])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        while !gate.join("paused").exists() {
            assert!(
                child.try_wait().unwrap().is_none(),
                "{op} ended before confirmation"
            );
            assert!(Instant::now() < deadline, "{op} never reached confirmation");
            thread::sleep(Duration::from_millis(20));
        }
        Confirmation {
            child,
            gate,
            resume,
        }
    }
}

impl Confirmation {
    fn finish(self, exit: i32, code: &str) -> String {
        drop(self.resume);
        let mut result = self.child.wait_with_output().unwrap();
        let trace: Value = serde_json::from_slice(&result.stderr).unwrap();
        result.stderr.clear();
        let body = response(result, exit);
        assert_eq!(body["error"]["code"], code);
        assert_eq!(trace["stage"], "confirmation");
        assert_eq!(
            trace["outcome"],
            if exit == 8 { "uncertain" } else { "failure" }
        );
        let message = text(&body["error"]["message"]);
        assert!(message.contains("confirmed"), "{message}");
        assert!(message.contains("sync status --remote"));
        for secret in ["synthetic secret", path(&self.gate)] {
            assert!(!message.contains(secret));
            assert!(!trace.to_string().contains(secret));
        }
        message.to_owned()
    }
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn confirmed_offer_and_cancel_preserve_intent_on_outage_and_local_lock_failure() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = ["--stop-evidence", "synthetic-stop"];
    let preview = a.sync(&id, "preview", &scope, 0);
    let args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    let publication = a.pause_confirmation(&id, "offer", &args);
    fs::write(publication.gate.join("offline"), "").unwrap();
    publication.finish(8, "UNKNOWN_WRITE_OUTCOME");
    let status = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(status["phase"], "publishing");
    assert_eq!(status["remote"]["decision"], "offered");
    let cancel = ["--transfer-id", text(&status["transfer_id"])];
    let withdrawal = a.pause_confirmation(&id, "cancel", &cancel);
    let lock = a.hold_registration(&id);
    withdrawal.finish(5, "LOCK_BUSY");
    drop(lock);
    let current = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(current["remote"]["decision"], "cancelled");
    assert_eq!(current["phase"], "publishing");
    assert_eq!(current["active"], false);
    a.blocked(&source);
    assert_eq!(a.sync(&id, "cancel", &cancel, 0)["active"], true);
    assert_eq!(events(&host.0, "mutation"), 2);
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn sender_observes_peer_acceptance_during_confirmation_and_never_republishes() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let target = b.device.fixture.dir("incoming");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = ["--stop-evidence", "synthetic-stop"];
    let preview = a.sync(&id, "preview", &scope, 0);
    let args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    let publication = a.pause_confirmation(&id, "offer", &args);
    let local = a.sync(&id, "status", &[], 0);
    assert_eq!(local["phase"], "publishing");
    let received = b.receive(&id, text(&local["transfer_id"]), &target, false);
    let approve = [
        "--target",
        path(&target),
        "--approve",
        text(&received["approval"]),
    ];
    let acceptance = b.pause_confirmation(&id, "activate", &approve);
    fs::write(host.0.join("move-after-blob"), "").unwrap();
    acceptance.finish(8, "UNKNOWN_WRITE_OUTCOME");
    fs::remove_file(host.0.join("move-after-blob")).unwrap();
    assert!(!host.0.join("moved-ref").exists());
    let accepting = b.sync(&id, "status", &[], 0);
    assert_eq!(accepting["phase"], "accepting");
    let retry = b.pause_accepted_retry(&id, &approve);
    let lock = b.hold_registration(&id);
    retry.finish(5, "LOCK_BUSY");
    drop(lock);
    assert_eq!(b.sync(&id, "status", &[], 0), accepting);
    assert_eq!(events(&host.0, "mutation"), 2);
    b.blocked(&target);
    assert_eq!(b.sync(&id, "activate", &approve, 0)["active"], true);
    let message = publication.finish(7, "AUTHORITY_UNVERIFIED");
    assert!(message.contains("peer already accepted"), "{message}");
    let current = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(current["remote"]["decision"], "accepted");
    assert_eq!(current["phase"], "publishing");
    assert_eq!(current["active"], false);
    a.blocked(&source);
    assert_eq!(events(&host.0, "mutation"), 2);
}

#[test]
#[ignore = "requires pinned Dolt, Git, GnuPG and Python 3"]
fn confirmation_rejects_an_unseen_commit_or_invalid_signature() {
    let host = Fixture::new();
    let a = Installation::new("source", &host.0);
    let b = Installation::new("peer", &host.0);
    let source = a.device.fixture.dir("workspace");
    let id = init(&a.device, &source);
    a.enroll(&b, &id, Some(&source));
    b.enroll(&a, &id, None);
    let scope = ["--stop-evidence", "synthetic-stop"];
    let preview = a.sync(&id, "preview", &scope, 0);
    let args = [&scope[..], &["--approve", text(&preview["approval"])]].concat();
    let publication = a.pause_confirmation(&id, "offer", &args);
    let state = host.0.join("state");
    let branch = "hive-control-test";
    // The offer signature still verifies under the same parent. The observed
    // commit itself must have been replayed before recording offered.
    let mut remote: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let tip = text(&remote["tips"][branch]).to_owned();
    let other = "e".repeat(40);
    remote["commits"][&other] = remote["commits"][tip].clone();
    remote["tips"][branch] = json!(other);
    fs::write(&state, remote.to_string()).unwrap();
    publication.finish(7, "AUTHORITY_UNVERIFIED");
    let local = a.sync(&id, "status", &["--remote"], 0);
    assert_eq!(local["remote"]["decision"], "offered");
    assert_eq!(local["phase"], "publishing");

    let cancel = ["--transfer-id", text(&local["transfer_id"])];
    let withdrawal = a.pause_confirmation(&id, "cancel", &cancel);
    // Same observed OID and decision, but a complete, unauthenticated body.
    let mut remote: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let tip = text(&remote["tips"][branch]).to_owned();
    let body = &mut remote["commits"][tip][2];
    let mut signed: Value = serde_json::from_str(text(body)).unwrap();
    signed["signature"] = json!("invalid");
    *body = json!(signed.to_string());
    fs::write(&state, remote.to_string()).unwrap();
    withdrawal.finish(7, "AUTHORITY_UNVERIFIED");
    assert_eq!(a.sync(&id, "status", &[], 0)["phase"], "publishing");
    a.blocked(&source);
    assert_eq!(events(&host.0, "mutation"), 2);
}
