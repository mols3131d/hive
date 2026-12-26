use super::{Sandbox, WORKSPACE_ID, assert_json_failure, private, registered_workspace};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Output;

const RECOVER: &[&str] = &["recover", "--previous-boot"];
const ABSENT_PID: i32 = i32::MAX;
const NONCE: &str = "a0000000-0000-4000-8000-000000000002";
const SECRET: &str = "a0000000-0000-4000-8000-000000000003";

struct Launch {
    sandbox: Sandbox,
    workspace: PathBuf,
    state: PathBuf,
    run: PathBuf,
}

fn stale_launch() -> (Launch, TcpListener) {
    let sandbox = Sandbox::new();
    let (workspace, state) = registered_workspace(&sandbox);
    let db = workspace.join("db");
    let noms = db.join(".dolt/noms");
    fs::create_dir_all(&noms).unwrap();
    private(&noms.join("manifest"), b"synthetic manifest");
    private(&noms.join("LOCK"), b"");

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = json!({
        "version": 2, "workspace_id": WORKSPACE_ID, "workspace_root": workspace,
        "pid": ABSENT_PID, "start_ticks": 1, "nonce": NONCE,
        "boot_id": "a0000000-0000-4000-8000-000000000001",
        "endpoint": {"port": port, "database": "db"}
    });
    private(&state.join("server.json"), server.to_string());
    let run = state.join(format!("run-{NONCE}"));
    fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
    let config = json!({
        "log_level": "error", "behavior": {"event_scheduler": "OFF"},
        "listener": {"host": "127.0.0.1", "port": port},
        "data_dir": db, "cfg_dir": run, "privilege_file": run.join("privileges.db")
    });
    private(
        &run.join("server-config.yaml"),
        config.to_string().replace('$', "$$"),
    );
    private(&run.join("reader-password"), SECRET);
    (
        Launch {
            sandbox,
            workspace,
            state,
            run,
        },
        listener,
    )
}

// Replacing a lock or private file with identical bytes still loses its identity.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u64, u32, Vec<u8>)> {
    let mut entries = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = path.symlink_metadata().unwrap();
        let bytes = if meta.is_dir() {
            entries.extend(snapshot(&path));
            Vec::new()
        } else {
            assert!(meta.is_file());
            fs::read(&path).unwrap()
        };
        entries.insert(path, (meta.ino(), meta.mode(), bytes));
    }
    entries
}

impl Launch {
    fn invoke(&self, command: &[&str]) -> Output {
        let base = ["--json", "--workspace", "workspace", "workspace"];
        let output = self.sandbox.run(&[&base[..], command].concat());
        assert!(output.stderr.is_empty(), "{command:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains(SECRET));
        output
    }

    #[track_caller]
    fn refused(&self, command: &[&str], code: &str, exit: i32) {
        let before = snapshot(&self.sandbox.0);
        let output = self.invoke(command);
        assert_json_failure(
            &output,
            command,
            &format!("workspace {}", command[0]),
            code,
            exit,
        );
        assert_eq!(snapshot(&self.sandbox.0), before);
    }
}

#[test]
fn only_explicit_recovery_clears_the_obsolete_launch_once_the_port_is_free() {
    let (launch, listener) = stale_launch();
    launch.refused(RECOVER, "RUNTIME_UNAVAILABLE", 7);
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    launch.refused(
        &["start", "--dolt-bin", "/fixture-dolt", "--port", &port],
        "AUTHORITY_UNVERIFIED",
        7,
    );

    let native = launch.workspace.join("db/.dolt/sql-server.info");
    private(&native, format!("{}:{port}:{SECRET}", ABSENT_PID - 1));
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
    private(&native, format!("{ABSENT_PID}:{port}:{SECRET}"));

    let mut expected = snapshot(&launch.sandbox.0);
    expected.remove(&launch.state.join("server.json")).unwrap();
    expected.retain(|path, _| !path.starts_with(&launch.run));
    let output = launch.invoke(RECOVER);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["command"], "workspace recover");
    assert_eq!(report["ok"], true);
    assert_eq!(report["data"]["workspace_id"], WORKSPACE_ID);
    assert_eq!(report["data"]["state"], "stopped");
    assert_eq!(report["data"]["outcome"], "previous_boot");
    assert!(!report.to_string().contains("pidfd_verified"));
    assert_eq!(snapshot(&launch.sandbox.0), expected);
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
}

#[test]
fn refuses_conflicting_lifecycle_and_store_locks() {
    let (launch, _) = stale_launch();
    for path in [
        launch.state.join("lock"),
        launch.workspace.join("db/.dolt/noms/LOCK"),
    ] {
        let held = fs::File::open(path).unwrap();
        held.try_lock().unwrap();
        launch.refused(RECOVER, "LOCK_BUSY", 5);
    }
}

#[test]
fn refuses_nonprivate_files_or_unexpected_launch_contents() {
    let (launch, _) = stale_launch();
    let config = launch.run.join("server-config.yaml");
    for path in [
        launch.state.join("active-root.json"),
        launch.state.join("server.json"),
        launch.workspace.join("db/.dolt/noms/LOCK"),
        config.clone(),
    ] {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    let unexpected = launch.run.join("unexpected");
    private(&unexpected, SECRET);
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
    fs::remove_file(unexpected).unwrap();
    fs::remove_file(config).unwrap();
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
}

#[test]
fn preserves_unexpected_nested_files_but_accepts_dolt_launch_metadata() {
    const EVENT: &str = "0123456789_-ABCDEFGHIQ.devts";
    let (launch, _) = stale_launch();
    let cfg = launch.run.join(".doltcfg");
    let dolt = launch.run.join(".dolt");
    let events = dolt.join("eventsData");
    let mut dirs = fs::DirBuilder::new();
    dirs.mode(0o700).recursive(true);
    dirs.create(&cfg).unwrap();
    dirs.create(&events).unwrap();
    private(&dolt.join("config_global.json"), "{}");
    private(&events.join("dolt.lock"), b"");
    private(&events.join(EVENT), b"synthetic event");

    for unexpected in [
        cfg.join("evidence"),
        events.join("pending-request.json"),
        dolt.join(EVENT),
    ] {
        private(&unexpected, SECRET);
        launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
        fs::remove_file(unexpected).unwrap();
    }
    let noms = dolt.join("noms");
    dirs.create(&noms).unwrap();
    private(&noms.join("LOCK"), SECRET);
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
    fs::remove_file(noms.join("LOCK")).unwrap();
    fs::remove_dir(noms).unwrap();

    let output = launch.invoke(RECOVER);
    assert!(output.status.success(), "{output:?}");
    assert!(!launch.run.exists());
}

#[test]
fn preserves_pending_requests_stop_proofs_and_interrupted_operations() {
    let (launch, _) = stale_launch();
    for name in ["starting", "project-slug-migration.json", "unknown"] {
        let path = launch.state.join(name);
        private(&path, SECRET);
        launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
        fs::remove_file(path).unwrap();
    }

    let pending = launch.state.join("pending-request.json");
    private(&pending, SECRET);
    launch.refused(RECOVER, "COMMIT_UNCERTAIN", 8);
    private(&launch.state.join("stopped-request.json"), SECRET);
    launch.refused(RECOVER, "COMMIT_UNCERTAIN", 8);
    fs::remove_file(pending).unwrap();
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
}

#[test]
fn refuses_current_boot_reused_pid_and_conflicting_launch_identity() {
    let (launch, _) = stale_launch();
    let path = launch.state.join("server.json");
    let server: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let current_boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    for (field, value) in [
        ("/boot_id", json!(current_boot.trim())),
        ("/pid", json!(std::process::id())),
        ("/workspace_id", json!(NONCE)),
        ("/workspace_root", json!("/another-root")),
        ("/endpoint/database", json!("other")),
        ("/nonce", json!(WORKSPACE_ID)),
    ] {
        let mut changed = server.clone();
        *changed.pointer_mut(field).unwrap() = value;
        private(&path, changed.to_string());
        launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
    }
    private(&path, server.to_string());
    private(&launch.run.join("server-config.yaml"), SECRET);
    launch.refused(RECOVER, "AUTHORITY_UNVERIFIED", 7);
}

#[test]
fn rejects_malformed_boot_id_and_server_json() {
    let (launch, _) = stale_launch();
    let path = launch.state.join("server.json");
    let mut server: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    server["boot_id"] = json!("malformed");
    private(&path, server.to_string());
    launch.refused(RECOVER, "INVALID_CONFIG", 2);
    private(&path, format!("{{{SECRET}"));
    launch.refused(RECOVER, "INVALID_CONFIG", 2);
}
