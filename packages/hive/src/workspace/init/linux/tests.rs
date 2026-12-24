use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::directory::{lock_target, open_directory};
use super::publication::{create_publication_sentinel, publish};
use super::target::{check_target_path, inspect};
use super::{PAYLOAD_ENTRIES, Prepared, new_uuid, private_dir, registration};
use crate::config_git::{EMPTY_GIT_TREE, InitialAssetProof};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config;

const FIXTURE_COMMIT: &str = "0123456789012345678901234567890123456789";
const FIXTURE_DESCRIPTOR: &str = concat!(
    "version: 2\n",
    "workspace_id: 01900000-0000-7000-8000-000000000001\n",
    "schema_version: 1\n",
    "policy_revision: c66b3c50150e18426485d134de92c6b311dac125\n",
    "bootstrap_layout: dolt-native-v1\n",
);
const FIXTURE_ID: &str = "01900000-0000-7000-8000-000000000001";

struct Publication {
    root: PathBuf,
    parent: PathBuf,
    target: PathBuf,
    payload: PathBuf,
}

impl Publication {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("hive-publish-test-{}", new_uuid().unwrap()));
        let parent = root.join("parent");
        let target = parent.join("target");
        let payload = root.join("payload");
        for path in [&root, &parent, &target, &payload] {
            private_dir(path).unwrap();
        }
        for name in PAYLOAD_ENTRIES {
            private_dir(&payload.join(name)).unwrap();
        }
        fs::create_dir_all(payload.join("db/.dolt/noms")).unwrap();
        fs::write(payload.join("db/.dolt/repo_state.json"), b"fixture state").unwrap();
        fs::write(payload.join("db/.dolt/noms/manifest"), b"fixture manifest").unwrap();
        let git = payload.join("assets/.git");
        fs::create_dir_all(git.join("refs/heads")).unwrap();
        fs::create_dir_all(git.join("objects/01")).unwrap();
        fs::write(git.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        fs::write(git.join("refs/heads/main"), format!("{FIXTURE_COMMIT}\n")).unwrap();
        fs::write(
            git.join("objects/01").join(&FIXTURE_COMMIT[2..]),
            b"fixture object",
        )
        .unwrap();
        fs::create_dir(git.join("objects/4b")).unwrap();
        fs::write(
            git.join("objects/4b").join(&EMPTY_GIT_TREE[2..]),
            b"fixture empty tree",
        )
        .unwrap();
        fs::write(payload.join(config::MARKER), FIXTURE_DESCRIPTOR).unwrap();
        Self {
            root,
            parent,
            target,
            payload,
        }
    }

    fn publish_with(&self, after_check: impl FnMut(usize)) -> Result<(), HiveError> {
        publish_fixture(&self.target, &self.payload, None, after_check, |_| Ok(()))
    }

    fn state(&self) -> PathBuf {
        self.root.join("xdg/hive")
    }
}

fn publish_fixture(
    path: &Path,
    source: &Path,
    state: Option<&Path>,
    mut after_check: impl FnMut(usize),
    verify_db: impl FnOnce(&File) -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    let (parent, target) = inspect(path)?;
    lock_target(&target)?;
    let payload = open_directory(source)?;
    let descriptor = OpenOptions::new()
        .read(true)
        .write(true)
        .open(source.join(config::MARKER))
        .unwrap();
    let db = open_directory(&source.join("db"))?;
    let dolt = open_directory(&source.join("db/.dolt"))?;
    let assets = open_directory(&source.join("assets"))?;
    let git = open_directory(&source.join("assets/.git"))?;
    let conversations = open_directory(&source.join("conversations"))?;
    let asset_proof = InitialAssetProof::capture(&git, FIXTURE_COMMIT.to_owned())?;
    let prepared = Prepared {
        db,
        dolt,
        assets,
        git,
        conversations,
        asset_proof,
        registration: state
            .map(|state| registration::FreshRegistration::new(state, path, FIXTURE_ID))
            .transpose()?,
    };
    let mut checks = 0;
    publish(
        &payload,
        &target,
        &prepared,
        &descriptor,
        FIXTURE_DESCRIPTOR.as_bytes(),
        || {
            check_target_path(path, &parent, &target)?;
            checks += 1;
            after_check(checks);
            Ok(())
        },
        verify_db,
    )
}

#[test]
fn registration_requires_opt_in_and_verified_moved_db() {
    let ordinary = Publication::new();
    ordinary.publish_with(|_| {}).unwrap();
    assert!(!ordinary.root.join("xdg").exists());

    let failed = Publication::new();
    let error = publish_fixture(
        &failed.target,
        &failed.payload,
        Some(&failed.state()),
        |_| {},
        |_| {
            Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "Wrong moved DB",
            ))
        },
    )
    .unwrap_err();
    assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
    assert!(!failed.root.join("xdg").exists());
    assert_unpublished(&failed.target);
}

#[test]
fn registration_refuses_existing_uuid_state_even_when_empty() {
    for occupied in [false, true] {
        let fixture = Publication::new();
        let workspaces = fixture.state().join("workspaces");
        for path in [
            fixture.root.join("xdg"),
            fixture.state(),
            workspaces.clone(),
        ] {
            private_dir(&path).unwrap();
        }
        let state = workspaces.join(FIXTURE_ID);
        private_dir(&state).unwrap();
        let record = state.join("active-root.json");
        if occupied {
            fs::write(&record, b"prior registration").unwrap();
        }
        let error = publish_fixture(
            &fixture.target,
            &fixture.payload,
            Some(&fixture.state()),
            |_| {},
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        assert_unpublished(&fixture.target);
        assert!(!state.join("lock").exists());
        if occupied {
            assert_eq!(fs::read(record).unwrap(), b"prior registration");
        } else {
            assert_eq!(fs::read_dir(state).unwrap().count(), 0);
        }
    }
}

#[test]
fn registration_refuses_linked_or_nonprivate_state_directories() {
    for linked in [false, true] {
        let fixture = Publication::new();
        let xdg = fixture.root.join("xdg");
        let other = fixture.root.join("other");
        private_dir(&xdg).unwrap();
        private_dir(&other).unwrap();
        if linked {
            symlink(&other, xdg.join("hive")).unwrap();
        } else {
            fs::create_dir(xdg.join("hive")).unwrap();
            fs::set_permissions(
                xdg.join("hive"),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
        }
        let result = publish_fixture(
            &fixture.target,
            &fixture.payload,
            Some(&fixture.state()),
            |_| {},
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_unpublished(&fixture.target);
        assert!(!fixture.state().join("workspaces").exists());
        assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    }
}

#[test]
fn registration_refuses_state_inside_other_workspace_and_git_assets() {
    for (marker, reason) in [
        (config::MARKER, "existing Hive workspace"),
        (".git/HEAD", "existing Git repository"),
    ] {
        let fixture = Publication::new();
        let other = fixture.root.join("other");
        private_dir(&other).unwrap();
        if marker == ".git/HEAD" {
            private_dir(&other.join(".git")).unwrap();
        }
        let marker_path = other.join(marker);
        fs::write(&marker_path, b"existing synthetic content").unwrap();
        let xdg = other.join("new-state");
        let error = publish_fixture(
            &fixture.target,
            &fixture.payload,
            Some(&xdg.join("hive")),
            |_| {},
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(error.code, ErrorCode::InvalidArgument));
        assert!(error.to_string().contains(reason));
        assert_unpublished(&fixture.target);
        assert!(!xdg.exists());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        assert_eq!(
            fs::read_dir(marker_path.parent().unwrap()).unwrap().count(),
            1
        );
        assert_eq!(
            fs::read(marker_path).unwrap(),
            b"existing synthetic content"
        );
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn target_replacement_after_last_prepublication_check_preserves_replacement() {
    let fixture = Publication::new();
    let moved = fixture.parent.join("moved");
    let error = fixture
        .publish_with(|check| {
            if check == 2 {
                fs::rename(&fixture.target, &moved).unwrap();
                private_dir(&fixture.target).unwrap();
                fs::write(fixture.target.join(config::MARKER), b"replacement").unwrap();
            }
        })
        .unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert_eq!(
        fs::read(fixture.target.join(config::MARKER)).unwrap(),
        b"replacement"
    );
    assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 1);
    assert!(moved.join("db").is_dir());
    assert_unpublished(&moved);
}

#[test]
fn parent_move_before_descriptor_check_leaves_staging_unpublished() {
    let fixture = Publication::new();
    let moved = fixture.root.join("moved");
    let error = fixture
        .publish_with(|check| {
            if check == 1 {
                fs::rename(&fixture.parent, &moved).unwrap();
                private_dir(&fixture.parent).unwrap();
                private_dir(&fixture.target).unwrap();
            }
        })
        .unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
    assert!(moved.join("target/db").is_dir());
    assert!(!moved.join("target").join(config::MARKER).exists());
    assert_eq!(
        fs::read(fixture.payload.join(config::MARKER)).unwrap(),
        FIXTURE_DESCRIPTOR.as_bytes()
    );
}

#[test]
fn parent_replacement_after_last_prepublication_check_is_refused() {
    let fixture = Publication::new();
    let moved = fixture.root.join("moved");
    let error = fixture
        .publish_with(|check| {
            if check == 2 {
                fs::rename(&fixture.parent, &moved).unwrap();
                private_dir(&fixture.parent).unwrap();
                private_dir(&fixture.target).unwrap();
            }
        })
        .unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
    assert_unpublished(&moved.join("target"));
}

#[test]
fn competing_descriptor_is_never_clobbered() {
    let fixture = Publication::new();
    let error = fixture
        .publish_with(|check| {
            if check == 5 {
                fs::write(fixture.target.join(config::MARKER), b"competing").unwrap();
            }
        })
        .unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert_eq!(
        fs::read(fixture.target.join(config::MARKER)).unwrap(),
        b"competing"
    );
    assert_eq!(
        fs::read(fixture.payload.join(config::MARKER)).unwrap(),
        FIXTURE_DESCRIPTOR.as_bytes()
    );
}

#[test]
fn publication_sentinel_creation_never_follows_or_replaces_a_symlink() {
    let fixture = Publication::new();
    let sentinel_name = config::INIT_PENDING.to_str().unwrap();
    let sentinel = fixture.target.join(sentinel_name);
    let other = fixture.root.join("keep");
    fs::write(&other, b"keep").unwrap();
    symlink(&other, &sentinel).unwrap();
    let target = open_directory(&fixture.target).unwrap();

    let error = create_publication_sentinel(&target, sentinel_name).unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert_eq!(fs::read_link(&sentinel).unwrap(), other);
    assert_eq!(fs::read(other).unwrap(), b"keep");
}

#[test]
fn changed_prepared_directory_is_not_published() {
    let fixture = Publication::new();
    let staged_assets = fixture.payload.join("assets");
    let error = fixture
        .publish_with(|check| {
            if check == 1 {
                fs::rename(&staged_assets, fixture.root.join("original-assets")).unwrap();
                private_dir(&staged_assets).unwrap();
                fs::write(staged_assets.join("keep"), b"replacement").unwrap();
            }
        })
        .unwrap_err();
    assert!(matches!(error.code, ErrorCode::ConcurrentChange));
    assert_eq!(
        fs::read(staged_assets.join("keep")).unwrap(),
        b"replacement"
    );
    assert!(!fixture.target.join("assets").exists());
    assert!(!fixture.target.join(config::MARKER).exists());
}

#[test]
fn missing_replaced_or_changed_git_repo_keeps_descriptor_unpublished() {
    for mode in ["missing", "replaced", "revision", "object", "tree"] {
        let fixture = Publication::new();
        let git = fixture.target.join("assets/.git");
        let error = fixture
            .publish_with(|check| {
                if check == 3 {
                    if mode == "revision" {
                        fs::write(git.join("refs/heads/main"), b"unexpected revision").unwrap();
                    } else if mode == "object" {
                        fs::write(
                            git.join("objects/01").join(&FIXTURE_COMMIT[2..]),
                            b"replacement object",
                        )
                        .unwrap();
                    } else if mode == "tree" {
                        fs::remove_file(git.join("objects/4b").join(&EMPTY_GIT_TREE[2..])).unwrap();
                    } else {
                        let original = fixture.root.join("original-git");
                        fs::rename(&git, &original).unwrap();
                        if mode == "replaced" {
                            private_dir(&git).unwrap();
                            fs::write(git.join("keep"), b"replacement").unwrap();
                        }
                    }
                }
            })
            .unwrap_err();
        if matches!(mode, "revision" | "object" | "tree") {
            assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        } else {
            assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        }
        assert_unpublished(&fixture.target);
        assert_eq!(
            fs::read(fixture.payload.join(config::MARKER)).unwrap(),
            FIXTURE_DESCRIPTOR.as_bytes()
        );
        if mode == "replaced" {
            assert_eq!(fs::read(git.join("keep")).unwrap(), b"replacement");
        }
    }
}

#[test]
fn readers_refuse_paused_and_killed_publications() {
    let (_, child_test) = concat!(module_path!(), "::publication_witness_child")
        .split_once("::")
        .unwrap();
    for (pause, mode) in [
        (2, "complete"),
        (2, "killed"),
        (3, "complete"),
        (3, "moved"),
        (3, "replaced"),
        (3, "killed"),
        (5, "killed"),
        (5, "registered-killed"),
        (5, "registered-complete"),
    ] {
        let fixture = Publication::new();
        let ready = fixture.root.join("ready");
        let mut writer = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", child_test, "--ignored"])
            .env_clear()
            .env("HIVE_TEST_PUBLICATION_ROOT", &fixture.root)
            .env("HIVE_TEST_PUBLICATION_MODE", mode)
            .env("HIVE_TEST_PUBLICATION_PAUSE", pause.to_string())
            .env("XDG_CONFIG_HOME", fixture.root.join("config"))
            .env("XDG_STATE_HOME", fixture.root.join("xdg"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if !wait_for(&ready) {
            let _ = writer.kill();
            let output = writer.wait_with_output().unwrap();
            panic!("Writer never reached its final path check: {output:?}");
        }
        let moved = fixture.root.join("moved");
        let moved_target = moved.join("target");
        let observed = if mode == "moved" {
            fs::rename(&fixture.parent, &moved).unwrap();
            private_dir(&fixture.parent).unwrap();
            private_dir(&fixture.target).unwrap();
            fs::write(fixture.target.join("keep"), b"replacement parent").unwrap();
            &moved_target
        } else {
            &fixture.target
        };
        assert!(!observed.join(config::MARKER).exists());
        let registration = fixture.state().join("workspaces").join(FIXTURE_ID);
        if mode.starts_with("registered-") {
            let record: Value =
                serde_json::from_slice(&fs::read(registration.join("active-root.json")).unwrap())
                    .unwrap();
            assert_eq!(
                record,
                json!({
                    "version": 2, "workspace_id": FIXTURE_ID, "workspace_root": observed,
                })
            );
            let lock = File::open(registration.join("lock")).unwrap();
            assert_eq!(lock.metadata().unwrap().mode() & 0o777, 0o600);
            assert_eq!(registration.metadata().unwrap().mode() & 0o777, 0o700);
            assert_eq!(
                registration
                    .join("active-root.json")
                    .metadata()
                    .unwrap()
                    .mode()
                    & 0o777,
                0o600
            );
            // SAFETY: The descriptor belongs to the open lock file.
            assert_eq!(
                unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                -1
            );
            assert_eq!(io::Error::last_os_error().kind(), io::ErrorKind::WouldBlock);
        }
        let pending = observed.join(config::INIT_PENDING.to_str().unwrap());
        if pause == 2 {
            assert!(pending.is_file());
            assert_incomplete(observed);
        } else {
            assert!(!pending.exists());
            assert_unpublished(observed);
        }

        if matches!(mode, "replaced" | "killed") {
            fs::rename(observed.join("db"), fixture.root.join("original-db")).unwrap();
            fs::create_dir(observed.join("db")).unwrap();
            fs::write(observed.join("db/keep"), b"replacement").unwrap();
        }
        if mode.ends_with("killed") {
            writer.kill().unwrap();
            assert!(!writer.wait().unwrap().success());
            assert!(!observed.join(config::MARKER).exists());
            if mode == "registered-killed" {
                assert!(registration.join("active-root.json").is_file());
            }
        } else {
            fs::write(fixture.root.join("release"), b"go").unwrap();
            let output = writer.wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        if mode.ends_with("complete") {
            let candidate = config::read_explicit(observed).unwrap();
            assert_eq!(
                candidate.workspace_id(),
                "01900000-0000-7000-8000-000000000001"
            );
        } else if pause == 2 {
            assert!(pending.is_file());
            assert_incomplete(observed);
        } else {
            assert!(!pending.exists());
            assert_unpublished(observed);
        }
        if mode == "moved" {
            assert_eq!(
                fs::read(fixture.target.join("keep")).unwrap(),
                b"replacement parent"
            );
            assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 1);
        }
        if matches!(mode, "replaced" | "killed") {
            assert_eq!(fs::read(observed.join("db/keep")).unwrap(), b"replacement");
        }
    }
}

fn selection_error(path: &Path) -> HiveError {
    config::read_explicit(path)
        .err()
        .expect("workspace must be hidden")
}

fn assert_unpublished(path: &Path) {
    assert!(!path.join(config::MARKER).exists());
    assert!(matches!(selection_error(path).code, ErrorCode::NotFound));
}

fn assert_incomplete(path: &Path) {
    let error = selection_error(path);
    assert!(matches!(error.code, ErrorCode::InvalidConfig));
    assert_eq!(error.to_string(), "Workspace initialization is incomplete.");
}

fn wait_for(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
#[ignore = "subprocess witness invoked by the publication test"]
fn publication_witness_child() {
    let Some(root) = std::env::var_os("HIVE_TEST_PUBLICATION_ROOT").map(PathBuf::from) else {
        return;
    };
    let pause = std::env::var("HIVE_TEST_PUBLICATION_PAUSE")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let mode = std::env::var("HIVE_TEST_PUBLICATION_MODE").unwrap();
    let state = root.join("xdg/hive");
    let result = publish_fixture(
        &root.join("parent/target"),
        &root.join("payload"),
        mode.starts_with("registered-").then_some(state.as_path()),
        |check| {
            if check == pause {
                fs::write(root.join("ready"), b"writer paused").unwrap();
                assert!(
                    wait_for(&root.join("release")),
                    "publication witness timed out"
                );
            }
        },
        |_| Ok(()),
    );
    if matches!(mode.as_str(), "moved" | "replaced") {
        assert!(matches!(
            result.unwrap_err().code,
            ErrorCode::ConcurrentChange
        ));
    } else {
        result.unwrap();
    }
    if mode == "registered-complete" {
        use crate::cli::{CommonOptions, DoltTargetArgs};

        let (_, status) = crate::workspace::status::observe(
            &CommonOptions {
                work_root: None,
                workspace: Some(root.join("parent/target")),
                project: None,

                format: None,
            },
            &DoltTargetArgs {
                workspace_id: None,
                database: None,
                port: None,
            },
        );
        let status = status.unwrap();
        assert_eq!(status["active_root"], "matched");
        assert_eq!(status["workspace_id"], FIXTURE_ID);
    }
}

#[test]
fn initializers_cannot_lock_the_same_directory_twice() {
    let fixture = Publication::new();
    let first = open_directory(&fixture.target).unwrap();
    let second = open_directory(&fixture.target).unwrap();
    lock_target(&first).unwrap();
    assert!(matches!(
        lock_target(&second).unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));
    // Release the lock explicitly before asserting immediate reacquisition
    // while other tests may be spawning child processes.
    // SAFETY: The first directory still owns its open descriptor.
    assert_eq!(unsafe { libc::flock(first.as_raw_fd(), libc::LOCK_UN) }, 0);
    drop(first);
    lock_target(&second).unwrap();
}
