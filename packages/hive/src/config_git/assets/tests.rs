use super::bundle::ASSET_BACKUP_REF;
use super::bundle::{AssetCheckout, restore_asset_bundle, verify_checkout_tree};
use std::env;
use std::path::PathBuf;
use std::{fs, os::unix::fs::symlink, time::SystemTime};

use super::*;
use crate::config_file::ScopedDirectory;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        Self::with_object_format("sha1")
    }

    fn with_object_format(format: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture =
            Self(env::temp_dir().join(format!("hive-asset-test-{}-{nonce}", std::process::id())));
        fs::create_dir(fixture.assets().parent().unwrap()).unwrap();
        fs::create_dir(fixture.assets()).unwrap();
        let format = format!("--object-format={format}");
        fixture.git(&["init", "--initial-branch=main", &format]);
        fixture
    }

    fn assets(&self) -> PathBuf {
        self.0.join("assets")
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .env_clear()
            .env("HOME", &self.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", env::var_os("PATH").unwrap())
            .current_dir(self.assets())
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                // Detached maintenance can race with the fixture's object-store walk.
                "-c",
                "maintenance.auto=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Build the tree directly so the over-budget test never materializes it.
fn repeated_blob(fixture: &Fixture, bytes: usize, count: usize) -> String {
    let git = |args: &[&str], input: &[u8]| {
        let output = execute_asset(
            isolated_git_command(&fixture.assets()).args(args),
            65,
            Some(input),
        )
        .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let blob = git(&["hash-object", "-w", "--stdin"], &vec![0; bytes]);
    let entries: String = (0..count)
        .map(|n| format!("100644 blob {blob}\tfile-{n}\n"))
        .collect();
    let tree = git(&["mktree"], entries.as_bytes());
    fixture.git(&["commit-tree", &tree, "-m", "Repeated blob"])
}

#[test]
fn handoff_checks_each_path_and_rejects_expansion_before_reset() {
    let fixture = Fixture::new();
    let git = || isolated_git_command(&fixture.assets());
    let mib = 1024 * 1024;
    let boundary = repeated_blob(&fixture, mib, 128);
    verify_checkout_tree(git, &boundary, AssetCheckout::Handoff).unwrap();

    let oversized = repeated_blob(&fixture, mib, 130);
    verify_checkout_tree(git, &oversized, AssetCheckout::Local).unwrap();
    fixture.git(&["update-ref", ASSET_BACKUP_REF, &oversized]);
    fixture.git(&["bundle", "create", "../assets.bundle", ASSET_BACKUP_REF]);
    let bundle = fixture.0.join("assets.bundle");
    assert!(fs::metadata(&bundle).unwrap().len() < 64 * 1024);
    let target = tempfile::tempdir_in(&fixture.0).unwrap();
    let command = || isolated_git_command(target.path());
    let err = restore_asset_bundle(
        |args| {
            assert!(!args.contains(&"reset"), "must reject before checkout");
            let out = execute_asset(command().args(args), 64 * 1024, None).unwrap();
            assert!(out.status.success(), "{args:?}");
            Ok(String::from_utf8(out.stdout).unwrap())
        },
        command,
        bundle.to_str().unwrap(),
        &oversized,
        AssetCheckout::Handoff,
    )
    .unwrap_err();
    assert!(matches!(err.code, ErrorCode::ContextLimit));
    assert!(!target.path().join("file-0").exists());
}

#[test]
fn handoff_limits_even_empty_blob_paths_and_supports_sha256() {
    let fixture = Fixture::with_object_format("sha256");
    let git = || isolated_git_command(&fixture.assets());
    let boundary = repeated_blob(&fixture, 0, 2048);
    verify_checkout_tree(git, &boundary, AssetCheckout::Handoff).unwrap();
    let oversized = repeated_blob(&fixture, 0, 2049);
    let err = verify_checkout_tree(git, &oversized, AssetCheckout::Handoff).unwrap_err();
    assert!(matches!(err.code, ErrorCode::ContextLimit));
    verify_checkout_tree(git, &oversized, AssetCheckout::Local).unwrap();
}

#[test]
fn handoff_checks_checkout_conversions_in_the_pinned_tree() {
    let fixture = Fixture::new();
    let assets = fixture.assets();
    let git = || isolated_git_command(&assets);
    fs::create_dir(assets.join("nested")).unwrap();
    fs::write(assets.join("nested/data.txt"), "line\n").unwrap();
    fs::write(
        assets.join("nested/.gitattributes"),
        "*.txt text eol=crlf\n",
    )
    .unwrap();
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "-m", "Expand newlines"]);
    let revision = fixture.git(&["rev-parse", "HEAD"]);
    fs::remove_file(assets.join("nested/.gitattributes")).unwrap();
    verify_checkout_tree(git, &revision, AssetCheckout::Local).unwrap();
    assert!(verify_checkout_tree(git, &revision, AssetCheckout::Handoff).is_err());
}

#[test]
fn asset_reads_use_the_declared_format_without_repository_config_includes() {
    for format in ["sha1", "sha256"] {
        let fixture = Fixture::with_object_format(format);
        let assets = fixture.assets();
        let relative = Path::new("bots/queen/SOUL.md");
        let soul = assets.join(relative);
        fs::create_dir_all(soul.parent().unwrap()).unwrap();
        fs::write(&soul, "synthetic").unwrap();
        fixture.git(&["add", "--all"]);
        fixture.git(&["commit", "-m", "Synthetic Soul"]);
        let commit = fixture.git(&["rev-parse", "HEAD"]);
        fixture.git(&["repack", "-ad"]);

        let git_dir = assets.join(".git");
        let config = git_dir.join("config");
        let mut original = fs::read(&config).unwrap();
        original.extend_from_slice(b"\n[include]\npath = broken-include\n");
        fs::write(&config, &original).unwrap();
        fs::write(git_dir.join("broken-include"), b"[invalid\n").unwrap();

        let ordinary = git_command(&assets)
            .args(["cat-file", "commit", &commit])
            .output()
            .unwrap();
        assert!(!ordinary.status.success());
        let directory = ScopedDirectory::open_absolute(&fixture.0).unwrap();
        assert_eq!(
            read_asset_blob(&directory, &commit, relative)
                .unwrap()
                .unwrap(),
            b"synthetic",
            "{format}"
        );
        assert_eq!(fs::read(&config).unwrap(), original);
    }
}

#[test]
fn asset_blob_reads_only_a_bounded_regular_entry_at_the_selected_commit() {
    let root = Fixture::new();
    let assets = root.assets();
    let relative = Path::new("bots/queen/SOUL.md");
    let soul = assets.join(relative);
    fs::create_dir_all(soul.parent().unwrap()).unwrap();
    let git = |args: &[&str]| root.git(args);
    let save = || {
        git(&["add", "--all"]);
        git(&["commit", "-m", "Synthetic asset snapshot"]);
        git(&["rev-parse", "HEAD"])
    };
    fs::write(soul.with_file_name("README.md"), "management").unwrap();
    let missing = save();
    fs::write(&soul, "committed").unwrap();
    let committed = save();
    let blob = git(&["rev-parse", "HEAD:bots/queen/SOUL.md"]);
    fs::write(&soul, vec![b'x'; MAX_BLOB_BYTES + 1]).unwrap();
    let oversized = save();
    fs::remove_file(&soul).unwrap();
    symlink("README.md", &soul).unwrap();
    let linked = save();
    fs::remove_file(&soul).unwrap();
    fs::write(&soul, "staged").unwrap();
    git(&["add", "--all"]);
    fs::write(&soul, "dirty").unwrap();
    let index = fs::read(assets.join(".git/index")).unwrap();

    let directory = ScopedDirectory::open_absolute(&root.0).unwrap();
    let read = |revision| read_asset_blob(&directory, revision, relative);
    assert_eq!(read(&committed).unwrap().unwrap(), b"committed");
    assert!(read(&missing).unwrap().is_none());
    let read_snapshot = |revision| {
        read_committed_asset_blob(&|| Ok(isolated_git_command(&assets)), revision, relative)
    };
    assert_eq!(read_snapshot(&committed).unwrap().unwrap(), b"committed");
    assert!(matches!(
        read_snapshot(&linked).unwrap_err().code,
        ErrorCode::InvalidConfig
    ));
    for (revision, expected) in [
        (&linked[..], ErrorCode::InvalidConfig),
        (&oversized, ErrorCode::InvalidConfig),
        (&blob, ErrorCode::ObjectUnavailable),
        (
            "0000000000000000000000000000000000000000",
            ErrorCode::ObjectUnavailable,
        ),
        ("HEAD", ErrorCode::InvalidArgument),
        (&committed[..12], ErrorCode::InvalidArgument),
    ] {
        assert_eq!(
            std::mem::discriminant(&read(revision).unwrap_err().code),
            std::mem::discriminant(&expected)
        );
    }
    assert_eq!(fs::read(assets.join(".git/index")).unwrap(), index);
    assert_eq!(git(&["rev-parse", "HEAD"]), linked);
    assert_eq!(fs::read_to_string(&soul).unwrap(), "dirty");

    fs::rename(&assets, root.0.join("elsewhere")).unwrap();
    symlink("elsewhere", &assets).unwrap();
    assert!(matches!(
        read(&committed).unwrap_err().code,
        ErrorCode::InvalidConfig
    ));
    fs::remove_file(&assets).unwrap();
    fs::create_dir(&assets).unwrap();
    symlink("../elsewhere/.git", assets.join(".git")).unwrap();
    assert!(matches!(
        read(&committed).unwrap_err().code,
        ErrorCode::InvalidConfig
    ));
    fs::remove_file(assets.join(".git")).unwrap();
    assert!(matches!(
        read(&committed).unwrap_err().code,
        ErrorCode::NotFound
    ));
}

#[test]
fn asset_repository_rejects_external_git_object_storage() {
    let fixture = Fixture::new();
    let assets = fixture.assets();
    let relative = Path::new("bots/queen/SOUL.md");
    let soul = assets.join(relative);
    fs::create_dir_all(soul.parent().unwrap()).unwrap();
    fs::write(&soul, "synthetic").unwrap();
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "-m", "Synthetic Soul"]);
    let commit = fixture.git(&["rev-parse", "HEAD"]);
    let entry = format!("{commit}:bots/queen/SOUL.md");
    let oid = fixture.git(&["rev-parse", &entry]);
    let objects = assets.join(".git/objects");
    let outside = fixture.0.join("other-object-store");
    let directory = ScopedDirectory::open_absolute(&fixture.0).unwrap();
    let inspect = || read_asset_blob(&directory, &commit, relative);
    let rejects_redirect = || {
        assert_eq!(fixture.git(&["cat-file", "blob", &entry]), "synthetic");
        assert!(matches!(
            inspect().unwrap_err().code,
            ErrorCode::InvalidConfig
        ));
    };

    fs::rename(&objects, &outside).unwrap();
    fs::create_dir_all(objects.join("info")).unwrap();
    let alternates = objects.join("info/alternates");
    fs::write(&alternates, format!("{}\n", outside.display())).unwrap();
    rejects_redirect();
    fs::remove_file(alternates).unwrap();
    fs::remove_dir(objects.join("info")).unwrap();
    fs::remove_dir(&objects).unwrap();

    symlink(&outside, &objects).unwrap();
    rejects_redirect();
    fs::remove_file(&objects).unwrap();
    fs::rename(&outside, &objects).unwrap();

    let loose = objects.join(&oid[..2]).join(&oid[2..]);
    fs::rename(&loose, &outside).unwrap();
    symlink(&outside, &loose).unwrap();
    rejects_redirect();
    fs::remove_file(&loose).unwrap();
    fs::rename(&outside, &loose).unwrap();

    fixture.git(&["repack", "-ad"]);
    assert_eq!(inspect().unwrap().unwrap(), b"synthetic");
    let pack = fs::read_dir(objects.join("pack"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension() == Some(OsStr::new("pack")))
        .unwrap();
    fs::rename(&pack, &outside).unwrap();
    symlink(&outside, &pack).unwrap();
    rejects_redirect();
}

#[test]
fn asset_reads_stay_pinned_when_the_objects_directory_is_swapped() {
    let fixture = Fixture::new();
    let foreign = Fixture::new();
    let relative = Path::new("SOUL.md");
    let save = |fixture: &Fixture, content| {
        fs::write(fixture.assets().join(relative), content).unwrap();
        fixture.git(&["add", "--all"]);
        fixture.git(&["commit", "-m", "Synthetic Soul"]);
        fixture.git(&["rev-parse", "HEAD"])
    };
    let selected = save(&fixture, "selected");
    let replacement = save(&foreign, "replacement");
    let root = ScopedDirectory::open_absolute(&fixture.0).unwrap();
    let repository = AssetRepository::open(&root).unwrap();

    let objects = fixture.assets().join(".git/objects");
    let original = fixture.0.join("original-objects");
    fs::rename(&objects, &original).unwrap();
    fs::rename(foreign.assets().join(".git/objects"), &objects).unwrap();
    assert_eq!(
        fixture.git(&["cat-file", "blob", &format!("{replacement}:SOUL.md")]),
        "replacement"
    );
    assert_eq!(
        repository.read(&selected, relative).unwrap().unwrap(),
        b"selected"
    );
    assert!(matches!(
        repository.read(&replacement, relative).unwrap_err().code,
        ErrorCode::ObjectUnavailable
    ));
    assert!(matches!(
        repository.verify_selection(&root).unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));

    fs::rename(&objects, foreign.assets().join(".git/objects")).unwrap();
    fs::rename(&original, &objects).unwrap();
    assert!(repository.verify_selection(&root).is_ok());
    fs::write(objects.join("info/alternates"), "\n").unwrap();
    assert!(matches!(
        repository.verify_selection(&root).unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));
}

#[test]
fn asset_path_rejects_a_substituted_intermediate_tree() {
    let fixture = Fixture::new();
    let assets = fixture.assets();
    let relative = Path::new("bots/queen/SOUL.md");
    for (directory, body) in [("bots", "selected"), ("other", "substituted")] {
        let path = assets.join(directory).join("queen/SOUL.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "-m", "Synthetic trees"]);
    let commit = fixture.git(&["rev-parse", "HEAD"]);
    let root = ScopedDirectory::open_absolute(&fixture.0).unwrap();
    let inspect = || read_asset_blob(&root, &commit, relative);
    assert_eq!(inspect().unwrap().unwrap(), b"selected");

    let loose = |entry| {
        let oid = fixture.git(&["rev-parse", entry]);
        assets.join(".git/objects").join(&oid[..2]).join(&oid[2..])
    };
    let tree = loose("HEAD:bots");
    fs::remove_file(&tree).unwrap();
    fs::copy(loose("HEAD:other"), tree).unwrap();
    assert_eq!(
        fixture.git(&["cat-file", "blob", "HEAD:bots/queen/SOUL.md"]),
        "substituted"
    );
    assert!(matches!(
        inspect().unwrap_err().code,
        ErrorCode::ObjectUnavailable
    ));
}

#[test]
fn asset_blob_rejects_bytes_that_do_not_match_the_selected_id() {
    let fixture = Fixture::new();
    let assets = fixture.assets();
    let relative = Path::new("SOUL.md");
    fs::write(assets.join(relative), "original").unwrap();
    fs::write(assets.join("other"), "modified").unwrap();
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "-m", "Synthetic blobs"]);
    let commit = fixture.git(&["rev-parse", "HEAD"]);
    let loose = |entry| {
        let oid = fixture.git(&["rev-parse", entry]);
        assets.join(".git/objects").join(&oid[..2]).join(&oid[2..])
    };
    let object = loose("HEAD:SOUL.md");
    fs::remove_file(&object).unwrap();
    fs::copy(loose("HEAD:other"), object).unwrap();
    assert_eq!(
        fixture.git(&["cat-file", "blob", "HEAD:SOUL.md"]),
        "modified"
    );

    let directory = ScopedDirectory::open_absolute(&fixture.0).unwrap();
    assert!(matches!(
        read_asset_blob(&directory, &commit, relative)
            .unwrap_err()
            .code,
        ErrorCode::ObjectUnavailable
    ));
}

#[test]
fn context_asset_commit_must_be_clean_and_exact() {
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let git = |args: &[&str]| {
        let result = isolated_git_command(&assets)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                // Detached maintenance can race with the object-store walk.
                "-c",
                "maintenance.auto=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    std::fs::write(assets.join("fixture.md"), b"synthetic asset\n").unwrap();
    git(&["add", "fixture.md"]);
    git(&["commit", "-qm", "Fixture"]);
    let pin = git(&["rev-parse", "HEAD"]);
    let candidate = crate::config_file::ScopedDirectory::open_absolute(root.path()).unwrap();
    let pinned = PinnedAssets::open(&candidate, &pin).unwrap();

    std::fs::write(assets.join("fixture.md"), b"dirty fixture\n").unwrap();
    assert!(matches!(
        pinned.recheck().unwrap_err().code,
        ErrorCode::DirtyConflict
    ));
    git(&["add", "fixture.md"]);
    assert!(matches!(
        pinned.recheck().unwrap_err().code,
        ErrorCode::DirtyConflict
    ));
    git(&["commit", "-qm", "Next"]);
    assert!(matches!(
        pinned.recheck().unwrap_err().code,
        ErrorCode::StaleRevision
    ));

    let next = git(&["rev-parse", "HEAD"]);
    let pinned = PinnedAssets::open(&candidate, &next).unwrap();
    std::fs::write(assets.join("untracked.md"), b"untracked synthetic asset").unwrap();
    assert!(matches!(
        pinned.recheck().unwrap_err().code,
        ErrorCode::DirtyConflict
    ));
    std::fs::remove_file(assets.join("untracked.md")).unwrap();
    git(&["update-index", "--assume-unchanged", "fixture.md"]);
    assert!(matches!(
        pinned.recheck().unwrap_err().code,
        ErrorCode::AuthorityUnverified
    ));
}
