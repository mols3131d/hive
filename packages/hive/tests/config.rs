#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "hive-config-{}-{timestamp}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for directory in ["home", "xdg", "invocation"] {
            fs::create_dir(root.join(directory)).unwrap();
        }
        Self(root.canonicalize().unwrap())
    }

    fn command(&self, program: &str, cwd: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.0.join("home"))
            .env("XDG_CONFIG_HOME", self.0.join("xdg"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PATH", std::env::var_os("PATH").unwrap())
            .current_dir(cwd);
        command
    }

    fn hive(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_hive"), cwd);
        command.args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.0.join("invocation"), args)
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.hive(cwd, args).output().unwrap()
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let output = self.command("git", cwd).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn init_repo(&self, name: &str) -> PathBuf {
        let root = self.0.join(name);
        fs::create_dir(&root).unwrap();
        self.git(&root, &["init", "-q", "--initial-branch=main"]);
        self.git(&root, &["config", "user.name", name]);
        self.git(
            &root,
            &["config", "user.email", &format!("{name}@example.test")],
        );
        root
    }

    fn commit(&self, root: &Path) {
        self.git(root, &["add", "."]);
        // Keep fixture commits from detaching background maintenance that races with snapshots.
        self.git(
            root,
            &[
                "-c",
                "maintenance.auto=false",
                "commit",
                "-qm",
                "Fixture",
                "--allow-empty",
            ],
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, contents: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn assert_redacted(output: &Output, private_values: &[&str]) {
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        for value in private_values {
            assert!(
                !text.contains(value),
                "diagnostic exposed a private fixture value"
            );
        }
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, entries: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, entries);
            } else {
                entries.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }

    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

fn assert_unchanged(root: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) {
    let after = snapshot(root);
    assert!(
        before.keys().eq(after.keys()),
        "file paths changed in {}",
        root.display()
    );
    for (path, contents) in before {
        assert!(
            &after[path] == contents,
            "contents changed in {}",
            root.join(path).display()
        );
    }
}

const DESCRIPTOR: &str = "version: 2
workspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b
schema_version: 1
policy_revision: c66b3c50150e18426485d134de92c6b311dac125
";
const SHOW: &[&str] = &["config", "show", "--scope", "workspace"];

fn show_workspace(fixture: &Sandbox, extra: &[&str]) -> Command {
    fixture.hive(&fixture.0.join("invocation"), &[SHOW, extra].concat())
}

fn json(output: Output, exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["command"], "config show");
    assert_eq!(result["ok"], exit == 0);
    assert!(result.get("context").is_none());
    result
}

fn error(output: Output, exit: i32, code: &str) {
    assert_redacted(&output, &["synthetic-private"]);
    let result = json(output, exit);
    assert!(result.get("data").is_none());
    assert_eq!(result["error"]["code"], code);
}

#[test]
fn descriptor_show_keeps_targets_read_only() {
    let fixture = Sandbox::new();

    let user = fixture.0.join("xdg/hive/config.yml");
    let default = fixture.0.join("user-default");
    let explicit = fixture.0.join("explicit");
    write(
        &user,
        "version: 1\nworkspace: ../../user-default\noutput: {format: json}\n",
    );
    write(&default.join("hive-workspace.yml"), DESCRIPTOR);
    write(&explicit.join("hive-workspace.yml"), DESCRIPTOR);
    write(
        &user.with_file_name("bindings.yml"),
        "synthetic-private: [\n",
    );
    write(
        &fixture.0.join("invocation/external.txt"),
        "synthetic project file",
    );
    let before = snapshot(&fixture.0);

    let state = fixture.0.join("state");
    let runtime = fixture.0.join("runtime");
    let selected = json(
        show_workspace(&fixture, &[])
            .env_remove("PATH")
            .env("XDG_STATE_HOME", &state)
            .env("XDG_RUNTIME_DIR", &runtime)
            .output()
            .unwrap(),
        0,
    );
    assert!(!state.exists());
    assert!(!runtime.exists());
    assert!(!default.join("db").exists());
    assert_eq!(
        selected["data"]["workspace_root"],
        default.to_str().unwrap()
    );
    assert_eq!(selected["data"]["user_config"], user.to_str().unwrap());
    assert_eq!(
        selected["data"]["sources"],
        serde_json::json!({"workspace": "global", "output_format": "global"})
    );

    let selected = json(
        show_workspace(&fixture, &["--workspace", "../explicit"])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(
        selected["data"]["workspace_root"],
        explicit.to_str().unwrap()
    );
    assert_eq!(
        selected["data"]["descriptor"],
        explicit.join("hive-workspace.yml").to_str().unwrap()
    );
    assert_eq!(
        selected["data"]["workspace_id"],
        "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b"
    );
    assert_eq!(
        selected["data"]["policy_revision"],
        "c66b3c50150e18426485d134de92c6b311dac125"
    );
    assert_eq!(selected["data"]["storage_schema_version"], 1);
    assert_eq!(
        selected["data"]["sources"],
        serde_json::json!({"workspace": "cli", "output_format": "global"})
    );
    assert_eq!(
        selected["data"]["verification"],
        serde_json::json!({
            "descriptor": "verified", "committed_identity": "unverified", "runtime": "unverified"
        })
    );

    for (target, exit, code) in [
        ("../synthetic-private-absent", 3, "NOT_FOUND"),
        ("https://synthetic-private.example", 2, "INVALID_CONFIG"),
        ("synthetic-private\n", 2, "INVALID_CONFIG"),
    ] {
        error(
            show_workspace(&fixture, &["--json", "--workspace", target])
                .output()
                .unwrap(),
            exit,
            code,
        );
    }
    error(
        show_workspace(
            &fixture,
            &["--json", "--workspace", "../explicit", "--authority"],
        )
        .output()
        .unwrap(),
        2,
        "INVALID_ARGUMENT",
    );
    assert_unchanged(&fixture.0, &before);

    symlink("absent", explicit.join("hive.yml")).unwrap();
    error(
        show_workspace(&fixture, &["--json", "--workspace", "../explicit"])
            .output()
            .unwrap(),
        4,
        "SCHEMA_INCOMPATIBLE",
    );
}

#[test]
fn uses_absolute_xdg_or_home_only_when_needed() {
    let fixture = Sandbox::new();
    let home_default = fixture.0.join("home/.local/share/hive/userdata");
    let xdg = fixture.0.join("xdg");
    let data_default = xdg.join("hive/userdata");
    write(&home_default.join("hive-workspace.yml"), DESCRIPTOR);
    write(&data_default.join("hive-workspace.yml"), DESCRIPTOR);
    write(
        &fixture.0.join("invocation/relative/hive/config.yml"),
        "bad: [",
    );
    write(
        &fixture.0.join("home/.config/hive/config.yml"),
        "version: 1\n",
    );
    let before = snapshot(&fixture.0);
    for value in [None, Some(""), Some("relative")] {
        let mut command = show_workspace(&fixture, &["--json"]);
        if let Some(value) = value {
            command
                .env("XDG_CONFIG_HOME", value)
                .env("XDG_DATA_HOME", value);
        } else {
            command
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("XDG_DATA_HOME");
        }
        let report = json(command.output().unwrap(), 0);
        assert_eq!(
            report["data"]["workspace_root"],
            home_default.to_str().unwrap()
        );
        assert_eq!(report["data"]["sources"]["workspace"], "xdg-default");
    }
    let selected = json(
        show_workspace(&fixture, &["--json"])
            .env_remove("HOME")
            .env("XDG_DATA_HOME", &xdg)
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(
        selected["data"]["workspace_root"],
        data_default.to_str().unwrap()
    );

    for home in [None, Some(""), Some("relative")] {
        for config_home in ["relative", xdg.to_str().unwrap()] {
            let mut command = show_workspace(&fixture, &["--json"]);
            command
                .env("XDG_CONFIG_HOME", config_home)
                .env("XDG_DATA_HOME", "relative");
            if let Some(home) = home {
                command.env("HOME", home);
            } else {
                command.env_remove("HOME");
            }
            error(command.output().unwrap(), 2, "INVALID_CONFIG");
        }
    }
    json(
        show_workspace(&fixture, &["--json", "--workspace", "../xdg/hive/userdata"])
            .env_remove("HOME")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap(),
        0,
    );
    error(
        show_workspace(&fixture, &["--json", "--workspace", "~/synthetic-private"])
            .env_remove("HOME")
            .output()
            .unwrap(),
        2,
        "INVALID_CONFIG",
    );
    json(
        show_workspace(
            &fixture,
            &["--json", "--workspace", "~/.local/share/hive/userdata"],
        )
        .output()
        .unwrap(),
        0,
    );
    assert_unchanged(&fixture.0, &before);
}

#[test]
fn rejects_unsafe_config_descriptor_and_workspace_paths() {
    let fixture = Sandbox::new();
    let target = fixture.0.join("candidate");
    let marker = target.join("hive-workspace.yml");
    let outside = fixture.0.join("outside");
    write(&outside, DESCRIPTOR);
    fs::create_dir(&target).unwrap();
    symlink(&outside, &marker).unwrap();
    error(
        show_workspace(&fixture, &["--json", "--workspace", "../candidate"])
            .output()
            .unwrap(),
        2,
        "INVALID_CONFIG",
    );
    fs::remove_file(&marker).unwrap();
    // Nonblocking opens must refuse FIFOs without waiting for a peer.
    assert!(
        fixture
            .command("mkfifo", &target)
            .arg(&marker)
            .status()
            .unwrap()
            .success()
    );
    error(
        show_workspace(&fixture, &["--json", "--workspace", "../candidate"])
            .output()
            .unwrap(),
        2,
        "INVALID_CONFIG",
    );
    fs::remove_file(&marker).unwrap();
    write(&marker, DESCRIPTOR);
    fs::create_dir_all(target.join("nested/child")).unwrap();
    let report = json(
        show_workspace(
            &fixture,
            &["--json", "--workspace", "../candidate/./nested/child/../.."],
        )
        .output()
        .unwrap(),
        0,
    );
    assert_eq!(report["data"]["workspace_root"], target.to_str().unwrap());
    symlink(&target, fixture.0.join("synthetic-private-link")).unwrap();
    for path in [
        "../synthetic-private-link",
        "../synthetic-private-link/../candidate",
        "../outside/../candidate",
    ] {
        error(
            show_workspace(&fixture, &["--json", "--workspace", path])
                .output()
                .unwrap(),
            2,
            "INVALID_CONFIG",
        );
    }

    let user = fixture.0.join("xdg/hive/config.yml");
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    symlink(&outside, &user).unwrap();
    error(
        show_workspace(&fixture, &["--json"]).output().unwrap(),
        2,
        "INVALID_CONFIG",
    );
    error(
        show_workspace(
            &fixture,
            &[
                "--json",
                "--workspace",
                "../synthetic-private-absent/../candidate",
            ],
        )
        .output()
        .unwrap(),
        3,
        "NOT_FOUND",
    );
}

#[test]
fn reports_strict_schema_errors_without_disclosing_inputs() {
    let fixture = Sandbox::new();
    let user = fixture.0.join("xdg/hive/config.yml");
    for input in [
        "workspace: synthetic-private",
        "version: '1'",
        "version: 1.0",
        "version: 1\nworkspace: null",
        "version: 1\nworkspace: https://user:synthetic-private@example.invalid",
        "version: 1\nworkspace: ''",
        "version: 1\nworkspace: 123",
        "version: 1\noutput: null",
        "version: 1\noutput: {format: null}",
        "version: 1\noutput: {format: synthetic-private}",
        "version: 1\noutput: {synthetic-private: json}",
        "version: 1\nworkspace: &synthetic-private path",
        "version: 1\nworkspace: *synthetic-private",
        "version: 1\nworkspace: !synthetic-private path",
        "version: 1\nworkspace: !!str synthetic-private",
        "version: 1\nversion: 1",
        "version: 1\n<<: {workspace: synthetic-private}",
        "version: 1\n---\nworkspace: synthetic-private",
    ] {
        write(&user, input);
        error(
            show_workspace(&fixture, &["--json"]).output().unwrap(),
            2,
            "INVALID_CONFIG",
        );
    }
    for incompatible in ["version: -1", "version: 2"] {
        write(&user, incompatible);
        error(
            show_workspace(&fixture, &["--json"]).output().unwrap(),
            4,
            "SCHEMA_INCOMPATIBLE",
        );
    }

    let marker = fixture.0.join("candidate/hive-workspace.yml");
    for (input, exit, code) in [
        (
            DESCRIPTOR.replace("version: 2", "version: '2'"),
            2,
            "INVALID_CONFIG",
        ),
        (
            DESCRIPTOR.replace("version: 2", "version: 1"),
            4,
            "SCHEMA_INCOMPATIBLE",
        ),
        (
            DESCRIPTOR.replace("schema_version: 1", "schema_version: 5"),
            4,
            "SCHEMA_INCOMPATIBLE",
        ),
        (
            DESCRIPTOR.replace("0195f1b2", "0195F1B2"),
            2,
            "INVALID_CONFIG",
        ),
        (
            DESCRIPTOR.replace(
                "c66b3c50150e18426485d134de92c6b311dac125",
                "synthetic-private",
            ),
            2,
            "INVALID_CONFIG",
        ),
        (
            format!("{DESCRIPTOR}synthetic-private: credential\n"),
            2,
            "INVALID_CONFIG",
        ),
        (
            format!("{DESCRIPTOR}#{}", "x".repeat(64 * 1024)),
            2,
            "INVALID_CONFIG",
        ),
    ] {
        write(&marker, input);
        error(
            show_workspace(&fixture, &["--json", "--workspace", "../candidate"])
                .output()
                .unwrap(),
            exit,
            code,
        );
    }
    write(&marker, b"\xff");
    error(
        show_workspace(&fixture, &["--json", "--workspace", "../candidate"])
            .output()
            .unwrap(),
        2,
        "INVALID_CONFIG",
    );
}

#[test]
fn rejects_tagged_field_names_and_accepts_quoted_tag_like_values() {
    let fixture = Sandbox::new();
    let candidate = fixture.0.join("xdg/hive/!!str candidate");
    let marker = candidate.join("hive-workspace.yml");
    let user = fixture.0.join("xdg/hive/config.yml");
    write(&marker, DESCRIPTOR);
    let config = "version: 1\nworkspace: '!!str candidate'\noutput: {format: json}\n";
    write(&user, config);
    let report = json(show_workspace(&fixture, &[]).output().unwrap(), 0);
    assert_eq!(
        report["data"]["workspace_root"],
        candidate.to_str().unwrap()
    );

    for (file, contents) in [
        (
            &marker,
            DESCRIPTOR.replacen("version:", "!!str version:", 1),
        ),
        (&user, config.replacen("version:", "!!str version:", 1)),
        (&user, config.replacen("format:", "!!str format:", 1)),
        (
            &user,
            config.replacen("format:", "!<tag:yaml.org,2002:str> format:", 1),
        ),
        (&user, config.replacen("format:", "! format:", 1)),
    ] {
        write(file, contents);
        let output = show_workspace(&fixture, &["--json"]).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "tagged key was accepted in {file:?}"
        );
        assert_redacted(&output, &["!!str", "tag:yaml.org"]);
        error(output, 2, "INVALID_CONFIG");
        write(file, if file == &marker { DESCRIPTOR } else { config });
    }
}

const RESOLVED: &[&str] = &["config", "show", "--json"];
const RESOURCE: &str = "0195f1b2-4000-7000-8000-000000000010";
const AREA: &str = "0195f1b2-4000-7000-8000-000000000001";
const PROJECT_V2: &str = "0195f1b2-4000-7000-8000-000000000020";
const OVERRIDE: &str = "0195f1b2-4000-7000-8000-000000000021";

#[test]
fn resolved_verification_target_is_all_or_nothing_and_scope_specific() {
    let fixture = Sandbox::new();
    let invocation = fixture.0.join("invocation");
    for options in [
        vec!["--workspace-id", RESOURCE],
        vec!["--database", "fixture_db", "--port", "1"],
        vec!["--database", "fixture_db", "--port"],
        vec![
            "--scope",
            "workspace",
            "--workspace-id",
            RESOURCE,
            "--database",
            "fixture_db",
            "--port",
            "1",
        ],
        vec![
            "--scope",
            "user",
            "--workspace-id",
            RESOURCE,
            "--database",
            "fixture_db",
            "--port",
            "1",
        ],
    ] {
        let output = fixture
            .hive(&invocation, &[RESOLVED, &options].concat())
            .output()
            .unwrap();
        error(output, 2, "INVALID_ARGUMENT");
    }
}

#[test]
fn resolved_verification_compares_descriptor_before_requesting_credentials() {
    let fixture = Sandbox::new();
    let invocation = fixture.0.join("invocation");
    let workspace = fixture.0.join("workspace");
    write(&workspace.join("hive-workspace.yml"), DESCRIPTOR);
    let run = |workspace_id| {
        let mut args = RESOLVED.to_vec();
        args.extend([
            "--workspace",
            workspace.to_str().unwrap(),
            "--workspace-id",
            workspace_id,
            "--database",
            "fixture_db",
            "--port",
            "1",
        ]);
        fixture
            .hive(&invocation, &args)
            .env_remove("HIVE_DOLT_USER")
            .env_remove("HIVE_DOLT_PASSWORD")
            .output()
            .unwrap()
    };
    error(run(RESOURCE), 7, "AUTHORITY_UNVERIFIED");
    let matched = json(run("0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b"), 2);
    assert_eq!(matched["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(matched["error"]["input"]["kind"], "dolt_target");
    assert_eq!(matched["error"]["input"]["source"], "cli");
    assert_eq!(
        matched["error"]["message"],
        "Set HIVE_DOLT_USER for the selected Dolt reader."
    );
}

fn binding_yaml(path: &str, workspace: &str) -> String {
    format!("  - path: {path}\n    workspace: {workspace}\n    resource_id: {RESOURCE}\n")
}

#[test]
fn resolved_selects_canonical_roots_and_reports_sources_offline() {
    let fixture = Sandbox::new();
    let external = fixture.init_repo("external");
    write(&external.join("src/README.md"), "Tracked project file\n");
    fixture.commit(&external);
    write(&external.join("src/untracked.txt"), "synthetic local file");
    write(&external.join(".git/hooks/pre-commit"), "synthetic hook");
    write(
        &fixture.0.join("invocation/notes/deep/example"),
        "non-Git resource",
    );
    write(
        &fixture.0.join("invocation/notes-other/example"),
        "sibling resource",
    );
    write(
        &fixture.0.join("invocation/notes/bindings.yml"),
        "synthetic-project-input: [",
    );
    for workspace in ["parent", "child", "user", "xdg/hive/userdata"] {
        write(
            &fixture.0.join(workspace).join("hive-workspace.yml"),
            DESCRIPTOR,
        );
    }
    let user = fixture.0.join("xdg/hive/config.yml");
    let bindings = user.with_file_name("bindings.yml");
    write(
        &user,
        "version: 1\nworkspace: ../../user\noutput: {format: json}\n",
    );
    let mut yaml = String::from("version: 2\nbindings:\n");
    yaml.push_str(&binding_yaml("../../invocation", "../../parent"));
    yaml.push_str(&binding_yaml(
        "../../invocation/notes/./deep/..",
        "../../child",
    ));
    yaml.push_str(&format!(
        "    area_id: {AREA}\n    project_id: {PROJECT_V2}\n"
    ));
    yaml.push_str(&binding_yaml("../../external", "../../child"));
    write(&bindings, yaml);
    let before = snapshot(&fixture.0);
    let inspect = |cwd: &Path, extra: &[&str]| {
        let output = fixture
            .hive(cwd, &[&["config", "show"][..], extra].concat())
            .env("PATH", fixture.0.join("no-executables"))
            .env("XDG_DATA_HOME", fixture.0.join("xdg"))
            .env("XDG_STATE_HOME", fixture.0.join("state"))
            .env("XDG_RUNTIME_DIR", fixture.0.join("runtime"))
            .output()
            .unwrap();
        json(output, 0)["data"].clone()
    };
    let deep = fixture.0.join("invocation/notes/deep");
    let report = inspect(&deep, &[]);
    assert_eq!(report["scope"], "resolved");
    assert_eq!(
        report["workspace_root"],
        fixture.0.join("child").to_str().unwrap()
    );
    assert_eq!(
        report["resource_root"],
        deep.parent().unwrap().to_str().unwrap()
    );
    assert_eq!(report["resource_id"], RESOURCE);
    assert_eq!(report["area_id"], AREA);
    assert_eq!(report["project_id"], PROJECT_V2);
    assert_eq!(report["binding"], bindings.to_str().unwrap());
    assert_eq!(report["user_config"], user.to_str().unwrap());
    assert_eq!(
        report["sources"],
        serde_json::json!({
            "workspace": "binding", "area": "binding", "project": "binding",
            "resource": "binding", "output_format": "global",
        })
    );
    assert_eq!(
        report["verification"],
        serde_json::json!({
            "descriptor": "verified", "committed_identity": "unverified",
            "runtime": "unverified", "scope_membership": "unverified",
        })
    );

    let sibling = fixture.0.join("invocation/notes-other");
    for report in [
        inspect(&sibling, &[]),
        inspect(&deep, &["--resource", "../.."]),
    ] {
        assert_eq!(
            report["workspace_root"],
            fixture.0.join("parent").to_str().unwrap()
        );
        assert!(report.get("area_id").is_none());
    }
    assert_eq!(
        inspect(&external.join("src"), &[])["sources"]["workspace"],
        "binding"
    );
    assert_eq!(inspect(&fixture.0, &[])["sources"]["workspace"], "global");

    let report = inspect(
        &deep,
        &[
            "--json",
            "--workspace",
            "../../../child",
            "--area",
            OVERRIDE,
            "--project",
            OVERRIDE,
        ],
    );
    assert_eq!(report["area_id"], OVERRIDE);
    assert_eq!(report["project_id"], OVERRIDE);
    assert_eq!(
        report["sources"],
        serde_json::json!({
            "workspace": "cli", "area": "cli", "project": "cli",
            "resource": "binding", "output_format": "cli",
        })
    );
    assert!(report.get("user_config").is_none());

    let report = inspect(
        &deep,
        &["--json", "--workspace", "../../../user", "--area", OVERRIDE],
    );
    assert_eq!(
        report["workspace_root"],
        fixture.0.join("user").to_str().unwrap()
    );
    assert_eq!(report["area_id"], OVERRIDE);
    assert_eq!(
        report["sources"],
        serde_json::json!({
            "workspace": "cli", "area": "cli", "output_format": "cli",
        })
    );
    for field in ["binding", "resource_id", "resource_root", "project_id"] {
        assert!(report.get(field).is_none(), "{field}");
    }
    assert!(!fixture.0.join("state").exists());
    assert!(!fixture.0.join("runtime").exists());
    assert_unchanged(&fixture.0, &before);

    // A foreign workspace's descriptor and scope are irrelevant to --workspace.
    write(
        &fixture.0.join("child/hive-workspace.yml"),
        "synthetic-private: [",
    );
    let report = inspect(&deep, &["--json", "--workspace", "../../../user"]);
    assert!(report.get("binding").is_none());

    write(&user, "version: 1\n");
    assert_eq!(
        inspect(&fixture.0, &["--json"])["sources"]["workspace"],
        "xdg-default"
    );

    // A supplied root is exact, even if an ancestor would apply implicitly.
    error(
        fixture.run_in(&deep, &[RESOLVED, &["--resource", "."]].concat()),
        3,
        "NOT_FOUND",
    );
}

#[test]
fn binding_without_workspace_uses_only_the_user_default() {
    let fixture = Sandbox::new();
    let user = fixture.0.join("xdg/hive/config.yml");
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    write(
        &fixture.0.join("xdg/hive/userdata/hive-workspace.yml"),
        DESCRIPTOR,
    );
    write(
        &user.with_file_name("bindings.yml"),
        format!("version: 2\nbindings:\n  - path: ../../invocation\n    resource_id: {RESOURCE}\n"),
    );
    write(&user, "version: 1\nworkspace: ../../workspace\n");
    let report = json(fixture.run(RESOLVED), 0);
    assert_eq!(report["data"]["sources"]["workspace"], "binding");
    assert_eq!(report["data"]["user_config"], user.to_str().unwrap());
    assert!(report["data"].get("legacy_binding_config").is_none());
    assert_eq!(
        report["data"]["workspace_root"],
        fixture.0.join("workspace").to_str().unwrap()
    );
    write(&user, "version: 1\n");
    let output = fixture
        .hive(&fixture.0.join("invocation"), RESOLVED)
        .env("XDG_DATA_HOME", fixture.0.join("xdg"))
        .output()
        .unwrap();
    error(output, 2, "INVALID_CONFIG");
}

#[test]
fn bindings_use_only_an_absolute_xdg_config_home_or_the_home_fallback() {
    let fixture = Sandbox::new();
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    let home_bindings = fixture.0.join("home/.config/hive/bindings.yml");
    write(
        &home_bindings,
        format!(
            "version: 2\nbindings:\n{}",
            binding_yaml("../../../invocation", "../../../workspace")
        ),
    );
    write(
        &fixture.0.join("invocation/relative/hive/bindings.yml"),
        "synthetic-private: [",
    );
    let before = snapshot(&fixture.0);
    for override_value in [None, Some(""), Some("relative")] {
        let mut command = fixture.hive(&fixture.0.join("invocation"), RESOLVED);
        if let Some(value) = override_value {
            command.env("XDG_CONFIG_HOME", value);
        } else {
            command.env_remove("XDG_CONFIG_HOME");
        }
        let report = json(command.output().unwrap(), 0);
        assert_eq!(report["data"]["binding"], home_bindings.to_str().unwrap());
    }
    assert_unchanged(&fixture.0, &before);
}

#[test]
fn bindings_refuse_invalid_selected_inputs_and_unsafe_files() {
    let fixture = Sandbox::new();
    let user = fixture.0.join("xdg/hive/config.yml");
    let bindings = user.with_file_name("bindings.yml");
    let workspace = fixture.0.join("workspace");
    write(&workspace.join("hive-workspace.yml"), DESCRIPTOR);
    write(
        &user,
        "version: 1\nworkspace: ../../workspace\noutput: {format: json}\n",
    );
    write(
        &fixture.0.join("invocation/child/example"),
        "synthetic resource file",
    );
    let binding = binding_yaml("../../invocation", "../../workspace");
    let valid = format!("version: 2\nbindings:\n{binding}");
    let duplicate = binding_yaml("../../invocation/child/..", "../../workspace");
    for (yaml, exit, code) in [
        (format!("{valid}{duplicate}"), 2, "INVALID_CONFIG"),
        (
            format!("{valid}    synthetic-private: forbidden\n"),
            2,
            "INVALID_CONFIG",
        ),
        (
            format!("{valid}    resource_id: {RESOURCE}\n"),
            2,
            "INVALID_CONFIG",
        ),
        (format!("{valid}    area_id: null\n"), 2, "INVALID_CONFIG"),
        (
            format!("{valid}    area_id: synthetic-private\n"),
            2,
            "INVALID_CONFIG",
        ),
        (
            valid.replace("version: 2", "version: 1"),
            4,
            "SCHEMA_INCOMPATIBLE",
        ),
        (
            valid.replace("- path:", "- &synthetic-private path:"),
            2,
            "INVALID_CONFIG",
        ),
        (
            valid.replace("- path:", "- !!map\n    path:"),
            2,
            "INVALID_CONFIG",
        ),
        (
            valid.replace("../../workspace", "../../absent"),
            3,
            "NOT_FOUND",
        ),
        (
            format!("{valid}    workspace_id: {OVERRIDE}\n"),
            7,
            "AUTHORITY_UNVERIFIED",
        ),
        (format!("{valid}---\n{{}}\n"), 2, "INVALID_CONFIG"),
    ] {
        write(&bindings, yaml);
        let output = fixture.run(&["config", "show"]);
        assert!(String::from_utf8_lossy(&output.stdout).contains("binding"));
        error(output, exit, code);
    }

    let broken_child = binding_yaml("../../invocation/child", "../../absent");
    write(&bindings, format!("{valid}{broken_child}"));
    error(
        fixture.run_in(&fixture.0.join("invocation/child"), RESOLVED),
        3,
        "NOT_FOUND",
    );
    for bytes in [vec![0xff], vec![b' '; 64 * 1024 + 1]] {
        write(&bindings, bytes);
        error(fixture.run(RESOLVED), 2, "INVALID_CONFIG");
    }
    fs::remove_file(&bindings).unwrap();
    symlink(&user, &bindings).unwrap();
    error(fixture.run(RESOLVED), 2, "INVALID_CONFIG");

    // Invalid explicit inputs win even with a malformed binding file.
    for (extra, exit, code) in [
        (&["--workspace", "../absent"][..], 3, "NOT_FOUND"),
        (&["--area", "synthetic-private"][..], 2, "INVALID_ARGUMENT"),
        (
            &["--project", "SYNTHETIC-PRIVATE"][..],
            2,
            "INVALID_ARGUMENT",
        ),
    ] {
        error(fixture.run(&[RESOLVED, extra].concat()), exit, code);
    }
}

#[test]
fn binding_selection_opens_only_the_winning_resource_path() {
    let fixture = Sandbox::new();
    let invocation = fixture.0.join("invocation");
    let child = invocation.join("child");
    fs::create_dir(&child).unwrap();
    symlink(&child, invocation.join("shortcut")).unwrap();
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    let yaml = fixture.0.join("xdg/hive/bindings.yml");
    let entry = |path: &str| binding_yaml(path, "../../workspace");
    let parent = entry("../../invocation");
    let unrelated = entry("../../unrelated-missing");
    write(&yaml, format!("version: 2\nbindings:\n{unrelated}{parent}"));
    for scope in [&[][..], &["--resource", ".."]] {
        let report = json(fixture.run_in(&child, &[RESOLVED, scope].concat()), 0);
        assert_eq!(
            report["data"]["resource_root"],
            invocation.to_str().unwrap()
        );
    }

    let duplicate = entry("../../unrelated-missing/another/..");
    write(
        &yaml,
        format!("version: 2\nbindings:\n{parent}{unrelated}{duplicate}"),
    );
    error(fixture.run(RESOLVED), 2, "INVALID_CONFIG");

    for (component, exit, code) in [
        ("missing", 3, "NOT_FOUND"),
        ("shortcut", 2, "INVALID_CONFIG"),
    ] {
        let winner = entry(&format!("../../invocation/{component}/../child"));
        write(&yaml, format!("version: 2\nbindings:\n{parent}{winner}"));
        for scope in [&[][..], &["--resource", "."]] {
            let output = fixture.run_in(&child, &[RESOLVED, scope].concat());
            error(output, exit, code);
        }
    }
}

#[test]
fn explicit_unbound_resource_precedes_malformed_user_config() {
    let fixture = Sandbox::new();
    write(
        &fixture.0.join("xdg/hive/config.yml"),
        "synthetic-private: [",
    );
    let message = "The CLI Resource directory has no exact machine-local binding.";
    let output = fixture.run(&["config", "show", "--resource", "."]);
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, format!("error: {message}\n").as_bytes());

    let output = fixture.run(&[RESOLVED, &["--resource", "."]].concat());
    let report = json(output, 3);
    assert_eq!(report["error"]["code"], "NOT_FOUND");
    assert_eq!(report["error"]["message"], message);
}

#[test]
fn exact_resource_validates_its_workspace_before_output_preferences() {
    let fixture = Sandbox::new();
    let user = fixture.0.join("xdg/hive/config.yml");
    let bindings = user.with_file_name("bindings.yml");
    for name in ["workspace", "foreign"] {
        write(&fixture.0.join(name).join("hive-workspace.yml"), DESCRIPTOR);
    }
    let exact = ["config", "show", "--resource", "."];
    let pair = [&exact[..], &["--workspace", "../workspace"]].concat();
    let header = "version: 2\nbindings:\n";
    let same_path = binding_yaml("../../invocation", "../../workspace");
    let wrong_id = format!("{same_path}    workspace_id: {OVERRIDE}\n");
    let malformed = "synthetic-private: [";
    for (binding, args, exit, code) in [
        (
            binding_yaml("../../invocation", "../../foreign"),
            pair.as_slice(),
            3,
            "NOT_FOUND",
        ),
        (wrong_id.clone(), pair.as_slice(), 7, "AUTHORITY_UNVERIFIED"),
        (wrong_id, exact.as_slice(), 7, "AUTHORITY_UNVERIFIED"),
    ] {
        write(&bindings, format!("{header}{binding}"));
        write(&user, "version: 1\n");
        let baseline = fixture.run(args);
        assert_eq!(baseline.status.code(), Some(exit));
        assert!(baseline.stdout.is_empty());
        write(&user, malformed);
        let output = fixture.run(args);
        assert_eq!(output.status.code(), baseline.status.code());
        assert_eq!(output.stdout, baseline.stdout);
        assert_eq!(output.stderr, baseline.stderr);
        let output = fixture.run(&[args, &["--json"]].concat());
        error(output, exit, code);
    }

    // A matching workspace ID alone still needs the configured workspace path.
    let id = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b";
    write(
        &bindings,
        format!(
            "{header}  - path: ../../invocation\n    resource_id: {RESOURCE}\n    workspace_id: {id}\n"
        ),
    );
    let json_pair = [&pair[..], &["--json"]].concat();
    error(fixture.run(&json_pair), 2, "INVALID_CONFIG");
    write(
        &user,
        "version: 1\nworkspace: ../../workspace\noutput: {format: json}\n",
    );
    let report = json(fixture.run(&pair), 0);
    assert_eq!(report["data"]["user_config"], user.to_str().unwrap());
    assert_eq!(report["data"]["sources"]["output_format"], "global");
    write(&bindings, format!("{header}{same_path}"));
    let report = json(fixture.run(&pair), 0);
    assert_eq!(report["data"]["sources"]["output_format"], "global");
}

#[test]
fn workspace_scope_preserves_descriptor_failure_diagnostics() {
    let fixture = Sandbox::new();
    for (selection, exit, code, message) in [
        (
            &["--workspace", "../absent"][..],
            3,
            "NOT_FOUND",
            "Workspace directory does not exist",
        ),
        (
            &["--area", RESOURCE][..],
            2,
            "INVALID_ARGUMENT",
            "Workspace descriptor inspection accepts only workspace and output selection.",
        ),
    ] {
        let output = show_workspace(&fixture, selection).output().unwrap();
        assert_eq!(output.status.code(), Some(exit));
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, format!("error: {message}\n").as_bytes());
        let output = show_workspace(&fixture, &[selection, &["--json"]].concat())
            .output()
            .unwrap();
        let report = json(output, exit);
        assert_eq!(report["error"]["code"], code);
        assert_eq!(report["error"]["message"], message);
    }
}

const STATUS_WORKSPACE_ID: &str = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b";

fn status_report(mut command: Command, args: &[&str], exit: i32) -> Value {
    let output = command.args(args).output().unwrap();
    assert_redacted(&output, &["synthetic-private"]);
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["command"], "workspace status");
    assert_eq!(report["ok"], exit == 0);
    report
}

#[test]
fn workspace_status_resolves_offline_without_creating_state() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("workspace");
    write(&root.join("hive-workspace.yml"), DESCRIPTOR);
    write(
        &fixture.0.join("xdg/hive/bindings.yml"),
        format!(
            "version: 2\nbindings:\n{}",
            binding_yaml("../../invocation", "../../workspace")
        ),
    );
    let before = snapshot(&fixture.0);
    let command = || {
        fixture.hive(
            &fixture.0.join("invocation"),
            &["workspace", "status", "--json"],
        )
    };
    let report = status_report(command(), &[], 0);
    assert_eq!(report["data"]["workspace_source"], "binding");
    assert_eq!(report["data"]["workspace_root"], root.to_str().unwrap());
    assert_eq!(report["data"]["active_root"], "unregistered");
    assert_eq!(report["data"]["state"], "unknown");
    assert_eq!(report["data"]["runtime"]["process"], "unrecorded");
    assert!(report["data"]["committed_identity"].is_null());

    let target = [
        "--workspace-id",
        STATUS_WORKSPACE_ID,
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let report = status_report(command(), &target, 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("HIVE_DOLT_USER")
    );
    let report = status_report(command(), &["--port", "3307"], 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    let report = status_report(command(), &invalid_database_target(), 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("database name")
    );
    let report = status_report(command(), &database_target(AREA, "fixture_db", "0"), 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Dolt port")
    );
    let late_options = fixture.hive(
        &fixture.0.join("invocation"),
        &["workspace", "status", "--unknown", "--json"],
    );
    let report = status_report(late_options, &[], 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    let report = status_report(command(), &["--workspace", "../missing"], 3);
    assert_eq!(report["error"]["code"], "NOT_FOUND");
    assert_eq!(snapshot(&fixture.0), before);
}

#[test]
fn workspace_status_explicit_root_does_not_require_a_binding_workspace() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("workspace");
    write(&root.join("hive-workspace.yml"), DESCRIPTOR);
    write(
        &fixture.0.join("xdg/hive/bindings.yml"),
        format!("version: 2\nbindings:\n  - path: ../../invocation\n    resource_id: {RESOURCE}\n"),
    );
    let before = snapshot(&fixture.0);
    let explicit = ["--workspace", "../workspace"];
    let command = fixture.hive(
        &fixture.0.join("invocation"),
        &["--json", "workspace", "status"],
    );
    let report = status_report(command, &explicit, 0);
    assert_eq!(report["data"]["workspace_source"], "cli");
    assert_eq!(report["data"]["workspace_root"], root.to_str().unwrap());

    let output = fixture.run(&[RESOLVED, &explicit].concat());
    let report = json(output, 2);
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("binding without a workspace")
    );
    assert_eq!(snapshot(&fixture.0), before);
}

fn invalid_database_target() -> [&'static str; 6] {
    database_target(STATUS_WORKSPACE_ID, "invalid.name", "3307")
}

fn database_target<'a>(workspace_id: &'a str, database: &'a str, port: &'a str) -> [&'a str; 6] {
    [
        "--workspace-id",
        workspace_id,
        "--database",
        database,
        "--port",
        port,
    ]
}

#[test]
fn workspace_status_checks_registration_and_scopes_state_to_its_uuid() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("workspace");
    write(&root.join("hive-workspace.yml"), DESCRIPTOR);
    write(&fixture.0.join("copy/hive-workspace.yml"), DESCRIPTOR);
    let workspaces = fixture.0.join("home/.local/state/hive/workspaces");
    let active = workspaces.join(STATUS_WORKSPACE_ID);
    let registration = active.join("active-root.json");
    let fields = serde_json::json!({
        "version": 2, "workspace_id": STATUS_WORKSPACE_ID, "workspace_root": root,
    });
    write(&registration, fields.to_string());
    write(
        &workspaces.join(AREA).join("server.json"),
        "synthetic-private",
    );
    let command = || {
        let mut command = fixture.hive(
            &fixture.0.join("invocation"),
            &["--json", "workspace", "status"],
        );
        command.env("XDG_STATE_HOME", "relative-state");
        command
    };
    let before = snapshot(&fixture.0);
    let report = status_report(command(), &["--workspace", "../workspace"], 0);
    assert_eq!(report["data"]["active_root"], "matched");
    let report = status_report(command(), &["--workspace", "../copy"], 7);
    assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert_eq!(snapshot(&fixture.0), before);

    write(&active.join("pending-request.json"), "synthetic-private");
    let report = status_report(command(), &["--workspace", "../workspace"], 0);
    assert_eq!(report["data"]["state"], "recovery_required");

    let mut mixed = fields.clone();
    mixed["workspace_id"] = AREA.into();
    write(&registration, mixed.to_string());
    let report = status_report(command(), &["--workspace", "../workspace"], 7);
    assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");

    write(
        &registration,
        r#"{"version":2,"version":2,"synthetic-private":"secret"}"#,
    );
    let report = status_report(command(), &["--workspace", "../workspace"], 2);
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");

    fs::remove_file(&registration).unwrap();
    symlink(workspaces.join(AREA).join("server.json"), &registration).unwrap();
    let report = status_report(command(), &["--workspace", "../workspace"], 2);
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");

    fs::remove_file(&registration).unwrap();
    write(&registration, fields.to_string());
    let other_state = fixture.0.join("other-state");
    fs::create_dir(&other_state).unwrap();
    symlink(workspaces.parent().unwrap(), other_state.join("hive")).unwrap();
    let mut linked = command();
    linked.env("XDG_STATE_HOME", other_state);
    let report = status_report(linked, &["--workspace", "../workspace"], 2);
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");
}

#[cfg(target_os = "linux")]
#[test]
fn workspace_commands_reject_state_at_or_below_the_selected_root() {
    let fixture = Sandbox::new();
    let xdg_state = fixture.0.join("state");
    let workspaces = xdg_state.join("hive/workspaces");
    let uuid_state = workspaces.join(STATUS_WORKSPACE_ID);
    let unused_dolt = fixture.0.join("unused-dolt");
    fs::create_dir_all(&uuid_state).unwrap();
    fs::set_permissions(&uuid_state, fs::Permissions::from_mode(0o700)).unwrap();
    for root in [&workspaces, &uuid_state] {
        write(&root.join("hive-workspace.yml"), DESCRIPTOR);
        let before = snapshot(&fixture.0);
        for args in [
            &["status"][..],
            &["stop"][..],
            &[
                "start",
                "--dolt-bin",
                unused_dolt.to_str().unwrap(),
                "--port",
                "3307",
            ][..],
        ] {
            let mut command = fixture.hive(
                &fixture.0.join("invocation"),
                &["--json", "--workspace", root.to_str().unwrap(), "workspace"],
            );
            let output = command
                .env("XDG_STATE_HOME", &xdg_state)
                .args(args)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
            assert!(output.stderr.is_empty());
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["command"], format!("workspace {}", args[0]));
            assert_eq!(report["error"]["code"], "INVALID_CONFIG");
            assert!(
                report["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("outside the selected workspace")
            );
            assert_eq!(snapshot(&fixture.0), before);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn workspace_status_checks_process_start_and_endpoint_independently() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("workspace");
    write(&root.join("hive-workspace.yml"), DESCRIPTOR);
    let state = fixture.0.join("local-state");
    let active = state.join("hive/workspaces").join(STATUS_WORKSPACE_ID);
    let registration = active.join("active-root.json");
    write(
        &registration,
        serde_json::json!({
            "version": 2, "workspace_id": STATUS_WORKSPACE_ID, "workspace_root": root,
        })
        .to_string(),
    );
    let stat = fs::read_to_string("/proc/self/stat").unwrap();
    let start_ticks: u64 = stat
        .rsplit_once(") ")
        .unwrap()
        .1
        .split_ascii_whitespace()
        .nth(19)
        .unwrap()
        .parse()
        .unwrap();
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let mut server = serde_json::json!({
        "version": 2, "workspace_id": STATUS_WORKSPACE_ID, "workspace_root": root,
        "pid": std::process::id(), "boot_id": boot_id.trim_end(), "start_ticks": start_ticks,
        "nonce": AREA, "endpoint": { "database": "fixture_db", "port": 3307 },
    });
    let server_path = active.join("server.json");
    write(&server_path, server.to_string());
    let command = || {
        let mut command = fixture.hive(
            &fixture.0.join("invocation"),
            &[
                "workspace",
                "status",
                "--json",
                "--workspace",
                "../workspace",
            ],
        );
        command.env("XDG_STATE_HOME", &state);
        command
    };
    let before = snapshot(&fixture.0);
    let report = status_report(command(), &[], 0);
    assert_eq!(report["data"]["runtime"]["process"], "pid_start_verified");
    assert_eq!(report["data"]["runtime"]["endpoint"], "recorded");
    assert_eq!(
        report["data"]["runtime"]["endpoint_ownership"],
        "unverified"
    );
    assert_eq!(report["data"]["state"], "unknown");

    let report = status_report(command(), &invalid_database_target(), 2);
    assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("database name")
    );

    let target = [
        "--workspace-id",
        STATUS_WORKSPACE_ID,
        "--database",
        "fixture_db",
        "--port",
        "3308",
    ];
    let report = status_report(command(), &target, 7);
    assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");
    let target = [
        "--workspace-id",
        AREA,
        "--database",
        "fixture_db",
        "--port",
        "3307",
    ];
    let report = status_report(command(), &target, 7);
    assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");
    assert_eq!(snapshot(&fixture.0), before);

    server["start_ticks"] = (start_ticks + 1).into();
    write(&server_path, server.to_string());
    let report = status_report(command(), &[], 7);
    assert_eq!(report["error"]["code"], "AUTHORITY_UNVERIFIED");
    for (target, syntax_error) in [
        (
            database_target("synthetic-private", "fixture_db", "3307"),
            "lowercase UUID",
        ),
        (
            database_target(STATUS_WORKSPACE_ID, "fixture_db", "0"),
            "Dolt port",
        ),
    ] {
        let report = status_report(command(), &target, 2);
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .contains(syntax_error)
        );
    }
}

#[test]
fn context_resolve_binds_the_committed_policy_contract_to_the_descriptor() {
    let fixture = Sandbox::new();
    let policy = fixture.init_repo("policy");
    let contract = policy.join("docs/architecture/dolt-mvp-contract.md");
    write(
        &contract,
        "# Synthetic contract\n\nsynthetic-private policy guidance\n",
    );
    fixture.commit(&policy);
    let pin = fixture.git(&policy, &["rev-parse", "HEAD"]);
    let workspace = fixture.0.join("v2-workspace");
    let descriptor = workspace.join("hive-workspace.yml");
    let actor = "fixture-actor";
    let id = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b";
    let descriptor_at = |pin: &str| {
        format!("version: 2\nworkspace_id: {id}\nschema_version: 1\npolicy_revision: {pin}\n")
    };
    write(&descriptor, descriptor_at(&pin));
    let common = [
        "context",
        "resolve",
        "--workspace",
        workspace.to_str().unwrap(),
        "--database",
        "fixture_db",
        "--port",
        "3307",
        "--workspace-id",
        id,
        "--policy-root",
        policy.to_str().unwrap(),
        "--actor",
        actor,
        "--task",
        "#1",
        "--json",
    ];
    let expect = |args: &[&str], exit, code| {
        let output = fixture.run(args);
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["ok"], false);
        assert_eq!(report["command"], "context resolve");
        assert_eq!(report["error"]["code"], code);
        assert!(report.get("data").is_none());
        report
    };

    for extra in [&["--role", "drone"][..], &["--role=queen"]] {
        expect(&[common.as_slice(), extra].concat(), 2, "INVALID_ARGUMENT");
    }
    let mut missing_actor = common.to_vec();
    missing_actor.retain(|arg| *arg != "--actor" && *arg != actor);
    expect(&missing_actor, 2, "INVALID_ARGUMENT");
    // The committed document remains the selected policy even with a dirty replacement.
    write(&contract, "");
    let report = expect(&common, 7, "AUTHORITY_UNVERIFIED");
    assert_eq!(report["context"]["policy_revision"], pin);
    assert!(!report.to_string().contains("synthetic-private"));
    let before = snapshot(&fixture.0);
    for candidate in [pin.as_str(), &"a".repeat(64)] {
        let report = expect(
            &[common.as_slice(), &["--asset-commit", candidate]].concat(),
            7,
            "AUTHORITY_UNVERIFIED",
        );
        assert!(report["context"].get("asset_commit").is_none());
    }
    for candidate in ["a123", &"A".repeat(40), &"z".repeat(40), &"a".repeat(65)] {
        expect(
            &[common.as_slice(), &["--asset-commit", candidate]].concat(),
            2,
            "INVALID_ARGUMENT",
        );
    }
    expect(
        &["context", "resolve", "--asset-commit", "--json"],
        2,
        "INVALID_ARGUMENT",
    );
    let mut invalid_target = common;
    let port = invalid_target
        .iter()
        .position(|arg| *arg == "--port")
        .unwrap();
    invalid_target[port + 1] = "0";
    let report = expect(&invalid_target, 2, "INVALID_ARGUMENT");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Dolt port")
    );
    assert_eq!(snapshot(&fixture.0), before);
    // The policy is verified, but no policy text is charged to this budget.
    expect(
        &[common.as_slice(), &["--budget", "1"]].concat(),
        7,
        "AUTHORITY_UNVERIFIED",
    );
    expect(
        &[common.as_slice(), &["--bot", id]].concat(),
        7,
        "AUTHORITY_UNVERIFIED",
    );
    expect(
        &[common.as_slice(), &["--bot", "not-an-id"]].concat(),
        2,
        "INVALID_ARGUMENT",
    );

    // A checkout at another commit cannot satisfy the pin even if the old object exists.
    fixture.commit(&policy);
    let report = expect(&common, 4, "INCOMPATIBLE_POLICY");
    assert!(report.get("context").is_none());
    let check_unavailable = || {
        let revision = fixture.git(&policy, &["rev-parse", "HEAD"]);
        write(&descriptor, descriptor_at(&revision));
        write(&contract, "synthetic-private working replacement");
        let report = expect(&common, 7, "POLICY_UNAVAILABLE");
        assert!(!report.to_string().contains("synthetic-private"));
    };
    check_unavailable();
    for invalid in [&b" \n"[..], b"synthetic-private\0", &[0xff]] {
        write(&contract, invalid);
        fixture.commit(&policy);
        check_unavailable();
    }
    fs::remove_file(&contract).unwrap();
    fixture.commit(&policy);
    check_unavailable();
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn context_resolve_accepts_only_bounded_exact_evidence_inputs() {
    let fixture = Sandbox::new();
    let policy = fixture.init_repo("policy");
    write(
        &policy.join("docs/architecture/dolt-mvp-contract.md"),
        "# Fixture policy\n",
    );
    fixture.commit(&policy);
    let pin = fixture.git(&policy, &["rev-parse", "HEAD"]);
    let root = fixture.0.join("workspace");
    let workspace = "01900000-0000-7000-8000-000000000001";
    let area = "01900000-0000-7000-8000-000000000002";
    let task = "01900000-0000-7000-8000-000000000003";
    let artifact = "01900000-0000-7000-8000-000000000004";
    let invocation = "01900000-0000-7000-8000-000000000005";
    write(
        &root.join("hive-workspace.yml"),
        format!(
            "version: 2\nworkspace_id: {workspace}\nschema_version: 1\npolicy_revision: {pin}\n"
        ),
    );
    let path = fixture.0.join("evidence.json");
    let file = path.to_str().unwrap();
    let common = [
        "context",
        "resolve",
        "--workspace",
        root.to_str().unwrap(),
        "--database",
        "fixture_db",
        "--port",
        "3307",
        "--workspace-id",
        workspace,
        "--policy-root",
        policy.to_str().unwrap(),
        "--actor",
        "fixture-actor",
        "--task",
        task,
        "--area",
        area,
    ];
    let expect = |extra: &[&str], exit, code| {
        let args = [common.as_slice(), extra, &["--json"]].concat();
        let output = fixture.run(&args);
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        assert_eq!(output.status.code(), Some(exit), "{report}");
        assert!(output.stderr.is_empty(), "{args:?}");
        assert_eq!(report["command"], "context resolve");
        assert_eq!(report["schema_version"], 2);
        assert_eq!(report["error"]["code"], code);
        assert!(report.get("data").is_none());
        report
    };
    let declaration = serde_json::json!({
        "version": 1, "evidence_id": "fixture-id", "revision": "r1", "source_ref": "fixture",
        "issuer_ref": "fixture-issuer", "workspace_id": workspace, "actor_ref": "fixture-actor",
        "area_id": area, "task_id": task, "operations": ["disclose_artifact_body"],
        "record": {"kind": "artifact", "id": artifact, "revision": "artifact-r1"},
        "invocation_id": invocation, "db_commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "valid_from": "2000-01-01T00:00:00Z", "expires_at": "2099-01-01T00:00:00Z",
        "withdrawn": false
    });
    let receipt = serde_json::json!({"directive_id": area, "request_id": invocation});
    let selected = [
        "--include-artifact",
        artifact,
        "--evidence-file",
        file,
        "--invocation-id",
        invocation,
    ];
    expect(&["--include-artifact", artifact], 7, "AUTHORITY_UNVERIFIED");
    expect(
        &[
            "--include-artifact",
            artifact,
            "--include-artifact",
            artifact,
        ],
        2,
        "INVALID_ARGUMENT",
    );
    expect(
        &["--evidence-file", file, "--evidence-file", file],
        2,
        "INVALID_ARGUMENT",
    );
    let ids: Vec<_> = (1..=26)
        .map(|id| format!("01900000-0000-7000-8000-00000000{id:04x}"))
        .collect();
    let excessive: Vec<_> = ids
        .iter()
        .flat_map(|id| ["--include-artifact", id.as_str()])
        .collect();
    expect(&excessive, 2, "CONTEXT_LIMIT");

    write(
        &path,
        serde_json::json!({"version": 1, "directive_receipts": [receipt]}).to_string(),
    );
    expect(&selected, 7, "AUTHORITY_UNVERIFIED");
    write(
        &path,
        serde_json::json!({"version": 1, "directive_receipts": [receipt, receipt]}).to_string(),
    );
    expect(&["--evidence-file", file], 2, "INVALID_ARGUMENT");
    write(
        &path,
        serde_json::json!({"version": 1, "handoff": receipt}).to_string(),
    );
    expect(
        &["--invocation-id", invocation, "--evidence-file", file],
        2,
        "INVALID_ARGUMENT",
    );

    let valid = serde_json::json!({"version": 1, "directive_receipts": [receipt], "artifacts": [declaration]});
    write(&path, valid.to_string());
    let report = expect(&selected, 7, "AUTHORITY_UNVERIFIED");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("verified pairing")
    );
    expect(
        &["--include-artifact", artifact, "--evidence-file", file],
        7,
        "AUTHORITY_UNVERIFIED",
    );
    expect(
        &["--evidence-file", file, "--invocation-id", invocation],
        6,
        "UNAUTHORIZED",
    );
    for (field, value, exit, code) in [
        ("actor_ref", "other-actor", 6, "UNAUTHORIZED"),
        ("area_id", workspace, 6, "UNAUTHORIZED"),
        ("task_id", workspace, 6, "UNAUTHORIZED"),
        ("issue_id", task, 2, "INVALID_ARGUMENT"),
        ("invocation_id", workspace, 6, "UNAUTHORIZED"),
        (
            "expires_at",
            "2001-01-01T00:00:00Z",
            7,
            "AUTHORITY_UNVERIFIED",
        ),
        ("unexpected", "synthetic-private", 2, "INVALID_ARGUMENT"),
    ] {
        let mut changed = valid.clone();
        changed["artifacts"][0][field] = value.into();
        write(&path, changed.to_string());
        let report = expect(&selected, exit, code);
        assert!(!report.to_string().contains("synthetic-private"));
    }
    for (object, replacements, message) in [
        (
            &receipt,
            [
                serde_json::json!([area, invocation]).to_string(),
                format!(
                    r#"{{"directive_id":"{area}","directive_id":"{area}","request_id":"{invocation}"}}"#
                ),
                format!(
                    r#"{{"directive_id":"{area}","request_id":"{invocation}","synthetic-private":true}}"#
                ),
            ],
            "The context evidence file is not a valid versioned JSON object.",
        ),
        (
            &declaration["record"],
            [
                serde_json::json!(["artifact", artifact, "artifact-r1"]).to_string(),
                format!(
                    r#"{{"kind":"artifact","kind":"artifact","id":"{artifact}","revision":"artifact-r1"}}"#
                ),
                format!(
                    r#"{{"kind":"artifact","id":"{artifact}","revision":"artifact-r1","synthetic-private":true}}"#
                ),
            ],
            "The workflow read declaration is malformed.",
        ),
    ] {
        for replacement in replacements {
            write(
                &path,
                valid.to_string().replace(&object.to_string(), &replacement),
            );
            let report = expect(&selected, 2, "INVALID_ARGUMENT");
            assert_eq!(
                report,
                serde_json::json!({
                    "schema_version": 2,
                    "ok": false,
                    "command": "context resolve",
                    "context": {"policy_revision": pin},
                    "error": {"code": "INVALID_ARGUMENT", "message": message},
                    "warnings": [],
                })
            );
        }
    }

    for content in [
        "{\"version\":1,\"version\":1}",
        "{\"version\":1,\"unexpected\":true}",
    ] {
        write(&path, content);
        expect(&["--evidence-file", file], 2, "INVALID_ARGUMENT");
    }
    let content = "{\"version\":1}";
    write(
        &path,
        format!("{content}{}", " ".repeat(256 * 1024 - content.len())),
    );
    expect(&["--evidence-file", file], 7, "AUTHORITY_UNVERIFIED");
    write(
        &path,
        format!("{content}{}", " ".repeat(256 * 1024 + 1 - content.len())),
    );
    expect(&["--evidence-file", file], 2, "CONTEXT_LIMIT");

    let link = fixture.0.join("linked-evidence.json");
    symlink(&path, &link).unwrap();
    expect(
        &["--evidence-file", link.to_str().unwrap()],
        2,
        "INVALID_ARGUMENT",
    );
    let parent_link = fixture.0.join("linked-directory");
    symlink(&fixture.0, &parent_link).unwrap();
    expect(
        &[
            "--evidence-file",
            parent_link.join("evidence.json").to_str().unwrap(),
        ],
        2,
        "INVALID_ARGUMENT",
    );
    let traversal = fixture.0.join("invocation/../evidence.json");
    expect(
        &["--evidence-file", traversal.to_str().unwrap()],
        2,
        "INVALID_ARGUMENT",
    );
    fs::remove_file(&path).unwrap();
    expect(&["--evidence-file", file], 7, "AUTHORITY_UNVERIFIED");
}

#[test]
fn legacy_config_blocks_selection_even_with_global_defaults_or_explicit_selectors() {
    let fixture = Sandbox::new();
    let old = fixture.0.join("xdg/hive/v2/config.yml");
    let new = fixture.0.join("xdg/hive/config.yml");
    for name in ["old", "new"] {
        write(&fixture.0.join(name).join("hive-workspace.yml"), DESCRIPTOR);
    }
    write(
        &old,
        "version: 2\nworkspace: ../../../old\noutput:\n  format: json\n",
    );
    write(
        &old.with_file_name("bindings.yml"),
        format!(
            "version: 2\nbindings:\n  - path: ../../../invocation\n    resource_id: {RESOURCE}\n"
        ),
    );

    for coexist in [false, true] {
        if coexist {
            write(
                &new,
                "version: 1\nworkspace: ../../new\noutput:\n  format: json\n",
            );
            write(
                &new.with_file_name("bindings.yml"),
                format!(
                    "version: 2\nbindings:\n  - path: ../../invocation\n    resource_id: {RESOURCE}\n"
                ),
            );
        }
        let before = snapshot(&fixture.0);
        for selectors in [
            &[][..],
            &["--resource", "."],
            &["--scope", "workspace"],
            &["--scope", "workspace", "--workspace", "../new"],
        ] {
            error(
                fixture.run(&[RESOLVED, selectors].concat()),
                2,
                "INVALID_CONFIG",
            );
        }
        assert_unchanged(&fixture.0, &before);
    }
}

#[test]
fn even_empty_or_dangling_legacy_config_paths_block_selection() {
    let fixture = Sandbox::new();
    let old = fixture.0.join("xdg/hive/v2");
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    let show = || {
        show_workspace(&fixture, &["--json", "--workspace", "../workspace"])
            .output()
            .unwrap()
    };
    json(show(), 0);
    fs::create_dir_all(&old).unwrap();
    error(show(), 2, "INVALID_CONFIG");
    fs::remove_dir(&old).unwrap();
    symlink("synthetic-private", &old).unwrap();
    error(show(), 2, "INVALID_CONFIG");
    assert!(old.is_symlink());
}

#[test]
fn explicit_binding_workspace_and_output_do_not_require_global_defaults() {
    let fixture = Sandbox::new();
    let global = fixture.0.join("xdg/hive/config.yml");
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    write(&global, "version: 1\noutput:\n  format: json\n");
    error(fixture.run(&[SHOW, &["--json"]].concat()), 3, "NOT_FOUND");
    write(&global, "version: 1\npassword: synthetic-private\n");
    error(
        fixture.run(&[SHOW, &["--json"]].concat()),
        2,
        "INVALID_CONFIG",
    );

    write(
        &global.with_file_name("bindings.yml"),
        format!(
            "version: 2\nbindings:\n{}",
            binding_yaml("../../invocation", "../../workspace")
        ),
    );
    for selectors in [&[][..], &["--resource", "."][..]] {
        let report = json(fixture.run(&[RESOLVED, selectors].concat()), 0);
        assert_eq!(report["data"]["sources"]["workspace"], "binding");
        assert_eq!(report["data"]["sources"]["output_format"], "cli");
        assert!(report["data"].get("user_config").is_none());
    }
    let output = fixture.run(&["config", "show", "--resource", "."]);
    assert_eq!(output.status.code(), Some(2));
    assert_redacted(&output, &["synthetic-private"]);
}

#[test]
fn global_defaults_reject_xdg_directory_aliases() {
    let fixture = Sandbox::new();
    let alias = fixture.0.join("xdg-alias");
    symlink(fixture.0.join("xdg"), &alias).unwrap();
    write(&fixture.0.join("workspace/hive-workspace.yml"), DESCRIPTOR);
    write(
        &fixture.0.join("xdg/hive/config.yml"),
        "version: 1\nworkspace: ../../workspace\n",
    );
    json(show_workspace(&fixture, &["--json"]).output().unwrap(), 0);
    let output = show_workspace(&fixture, &["--json"])
        .env("XDG_CONFIG_HOME", &alias)
        .output()
        .unwrap();
    error(output, 2, "INVALID_CONFIG");
}

#[cfg(target_os = "linux")]
#[test]
fn work_root_selection_is_local_and_explicit_overrides_do_not_save() {
    let fixture = Sandbox::new();
    let root = fixture.init_repo("project");
    fixture.commit(&root);
    let second = fixture.0.join("second");
    fixture.git(
        &root,
        &[
            "worktree",
            "add",
            "--detach",
            second.to_str().unwrap(),
            "HEAD",
        ],
    );
    let workspace = fixture.0.join("data");
    let other = fixture.0.join("other-data");
    write(&workspace.join("hive-workspace.yml"), DESCRIPTOR);
    write(&other.join("hive-workspace.yml"), DESCRIPTOR);
    let settings = root.join(".local/hive/hive.yml");
    let project = "0195f1b2-4000-7000-8000-000000000024";
    let area = "0195f1b2-4000-7000-8000-000000000025";
    let different_area = "0195f1b2-4000-7000-8000-000000000026";
    let scope_report = ["--json", "config", "show", "--scope", "work-root"];
    let contents = format!(
        "version: 1\nwork_root: {}\nworkspace: {}\nworkspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b\narea_id: {area}\nproject_id: {project}\n",
        root.display(),
        workspace.display(),
    );
    write(&settings, &contents);
    let child = root.join("child");
    fs::create_dir(&child).unwrap();
    let report = json(fixture.run_in(&child, &scope_report), 0);
    assert_eq!(report["data"]["project_id"], project);
    assert_eq!(
        report["data"]["policy_revision"],
        "c66b3c50150e18426485d134de92c6b311dac125"
    );
    assert_eq!(report["data"]["sources"]["workspace"], "work-root");
    assert_eq!(
        report["data"]["verification"]["scope_membership"],
        "unverified"
    );
    let report = json(
        fixture.run_in(
            &child,
            &[&scope_report[..], &["--area", different_area]].concat(),
        ),
        0,
    );
    assert_eq!(report["data"]["area_id"], different_area);
    assert_eq!(report["data"]["sources"]["area"], "cli");
    assert_eq!(report["data"]["sources"]["project"], "work-root");
    assert_eq!(fs::read_to_string(&settings).unwrap(), contents);

    error(
        fixture.run_in(
            &child,
            &[&scope_report[..], &["--workspace", other.to_str().unwrap()]].concat(),
        ),
        2,
        "INVALID_ARGUMENT",
    );
    let report = json(fixture.run_in(&second, &scope_report), 2);
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hive config setup")
    );
    let missing = fixture.run_in(&second, &["--json", "artifact", "list"]);
    assert_eq!(missing.status.code(), Some(2));
    let report: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(report["command"], "artifact list");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hive config setup")
    );
    assert!(!second.join(".local").exists());

    write(&second.join(".local/hive/hive.yml"), &contents);
    error(fixture.run_in(&second, &scope_report), 2, "INVALID_CONFIG");
    write(&settings, format!("{contents}role: synthetic-private\n"));
    error(fixture.run_in(&child, &scope_report), 2, "INVALID_CONFIG");
}

#[cfg(target_os = "linux")]
#[test]
fn non_git_children_reuse_the_nearest_selection_without_crossing_worktree_boundaries() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("plain");
    let workspace = fixture.0.join("data");
    let child = root.join("child/nested");
    let inner = root.join("child");
    fs::create_dir_all(&child).unwrap();
    write(&workspace.join("hive-workspace.yml"), DESCRIPTOR);
    let area = "0195f1b2-4000-7000-8000-000000000025";
    let first = "0195f1b2-4000-7000-8000-000000000024";
    let nearest = "0195f1b2-4000-7000-8000-000000000026";
    let settings = |path: &Path, project: &str| {
        format!(
            "version: 1\nwork_root: {}\nworkspace: {}\nworkspace_id: 0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b\narea_id: {area}\nproject_id: {project}\n",
            path.display(),
            workspace.display(),
        )
    };
    let show = ["--json", "config", "show", "--scope", "work-root"];
    write(&root.join(".local/hive/hive.yml"), settings(&root, first));
    let report = json(fixture.run_in(&child, &show), 0);
    assert_eq!(report["data"]["project_id"], first);
    assert_eq!(report["data"]["sources"]["work_root"], "ancestor");

    write(
        &inner.join(".local/hive/hive.yml"),
        settings(&inner, nearest),
    );
    let report = json(fixture.run_in(&child, &show), 0);
    assert_eq!(report["data"]["project_id"], nearest);
    let exact = [&show[..], &["--work-root", root.to_str().unwrap()]].concat();
    let report = json(fixture.run_in(&child, &exact), 0);
    assert_eq!(report["data"]["project_id"], first);
    assert_eq!(report["data"]["sources"]["work_root"], "cli");

    // An explicit unconfigured child does not fall back to its saved ancestors.
    let exact_child = [&show[..], &["--work-root", child.to_str().unwrap()]].concat();
    error(fixture.run_in(&child, &exact_child), 2, "INVALID_CONFIG");
    error(
        fixture.run_in(&fixture.0.join("invocation"), &show),
        2,
        "INVALID_CONFIG",
    );

    let git = fixture.init_repo("git");
    fixture.commit(&git);
    let linked = root.join("linked");
    fixture.git(
        &git,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
    error(fixture.run_in(&linked, &show), 2, "INVALID_CONFIG");
    let result = fixture.run_in(&linked, &["--json", "artifact", "list"]);
    assert_eq!(result.status.code(), Some(2));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hive config setup")
    );
    assert!(!linked.join(".local").exists());
}

#[test]
fn exact_resource_uses_configured_json_for_missing_workspace_and_success() {
    let fixture = Sandbox::new();
    let global = fixture.0.join("xdg/hive/config.yml");
    let workspace = fixture.0.join("missing");
    write(
        &global,
        "version: 1\nworkspace: ../../missing\noutput:\n  format: json\n",
    );
    let exact = ["config", "show", "--resource", "."];
    for target in ["", "    workspace: ../../missing\n"] {
        let descriptor = workspace.join("hive-workspace.yml");
        if descriptor.exists() {
            fs::remove_file(&descriptor).unwrap();
        }
        write(
            &global.with_file_name("bindings.yml"),
            format!(
                "version: 2\nbindings:\n  - path: ../../invocation\n    resource_id: {RESOURCE}\n{target}"
            ),
        );
        error(fixture.run(&exact), 3, "NOT_FOUND");
        write(&descriptor, DESCRIPTOR);
        let report = json(fixture.run(&exact), 0);
        assert_eq!(report["data"]["sources"]["output_format"], "global");
        assert_eq!(
            report["data"]["workspace_root"],
            workspace.to_str().unwrap()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn non_git_discovery_skips_unrelated_links_and_rejects_a_linked_candidate() {
    let fixture = Sandbox::new();
    let parent = fixture.0.join("parent");
    let child = parent.join("child");
    let elsewhere = fixture.0.join("elsewhere");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, parent.join(".local")).unwrap();
    let show = ["--json", "config", "show", "--scope", "work-root"];
    let report = json(fixture.run_in(&child, &show), 2);
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("hive config setup")
    );
    assert!(!child.join(".local").exists());

    write(&elsewhere.join("hive/hive.yml"), "version: 1\n");
    let report = json(fixture.run_in(&child, &show), 2);
    assert_eq!(report["error"]["code"], "INVALID_CONFIG");
    assert!(
        report["error"]["message"]
            .as_str()
            .unwrap()
            .contains("within its directory")
    );
    assert!(!child.join(".local").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn new_work_roots_require_an_xdg_selection_before_opening_the_workspace() {
    let fixture = Sandbox::new();
    let root = fixture.0.join("invocation");
    write(
        &fixture.0.join("xdg/hive/config.yml"),
        "version: 1\noutput: {format: json}\n",
    );
    let before = snapshot(&fixture.0);
    for args in [
        &["config", "setup"][..],
        &[
            "--workspace",
            "synthetic-private",
            "config",
            "setup",
            "--json",
        ],
        &[
            "config",
            "setup",
            "--workspace",
            "synthetic-private",
            "--workspace-id",
            STATUS_WORKSPACE_ID,
            "--database",
            "db",
            "--port",
            "3306",
            "--area",
            AREA,
            "--project",
            PROJECT_V2,
        ],
    ] {
        let output = fixture.run(args);
        assert_redacted(&output, &["synthetic-private"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["command"], "config setup");
        assert_eq!(report["error"]["code"], "INVALID_ARGUMENT");
        let message = report["error"]["message"].as_str().unwrap();
        assert!(message.contains("--workspace-slug") && message.contains("--from-file"));
    }
    let help = fixture.run(&["config", "setup", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("--workspace-slug") && help.contains("--from-file"));
    assert!(!help.contains("--workspace <PATH>"));
    let text = fixture.run(&["config", "setup", "--format", "text"]);
    assert_eq!(text.status.code(), Some(2));
    assert!(text.stdout.is_empty());
    assert!(
        String::from_utf8(text.stderr)
            .unwrap()
            .contains("--workspace-slug")
    );
    // Operator validation must not preempt the agent authorization boundary.
    let agent = fixture.run(&["--agent", "--json", "config", "setup"]);
    assert_eq!(agent.status.code(), Some(6));
    assert!(!root.join(".local").exists());
    assert!(!fixture.0.join("xdg/hive/work-roots").exists());
    assert_unchanged(&fixture.0, &before);
}
