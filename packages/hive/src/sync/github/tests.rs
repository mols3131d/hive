use super::*;
use std::os::unix::fs::PermissionsExt;
use std::{env, fs, path::PathBuf, process::Command};

const TX: &str = "0195f1b2-5000-7000-8000-000000000001";

#[test]
fn graphql_file_contents_use_standard_base64() {
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(&[251, 255, 255]), "+///");
}

// Use a child test to isolate PATH without mutating the runner's environment.
// Only the fixture can be found, even if the real gh is installed.
#[test]
fn github_protocol() {
    run_host("protocol");
}

#[test]
fn github_publication_outcomes() {
    run_host("publication");
}

fn run_host(case: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gh");
    fs::write(&path, include_bytes!("fake_gh.py")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let (_, name) = concat!(module_path!(), "::synthetic_host")
        .split_once("::")
        .unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env_clear()
        .env("PATH", dir.path())
        .env("FAKE_GH_DIR", dir.path())
        .env("FAKE_GH_CASE", case)
        .env("TMPDIR", dir.path())
        .env("CLICOLOR_FORCE", "1")
        .env("GH_FORCE_TTY", "120")
        .env("GH_DEBUG", "api")
        .env("NO_COLOR", "0")
        .env("GH_TOKEN", "synthetic-token")
        .env("FAKE_GH_CHECK_ENV", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success() && dir.path().join("state").is_file(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "run via github_protocol with isolated fixture"]
fn synthetic_host() {
    let Some(root) = env::var_os("FAKE_GH_DIR") else {
        return;
    };
    assert_eq!(Some(&root), env::var_os("PATH").as_ref());
    let root = PathBuf::from(root);
    assert_eq!(
        fs::read(root.join("gh")).unwrap(),
        include_bytes!("fake_gh.py")
    );
    let fail = |name: &str| fs::write(root.join(name), "").unwrap();
    let clear = |name: &str| fs::remove_file(root.join(name)).unwrap();
    let host = Github {
        repo: "example/transfer".to_owned(),
        repo_id: 101,
        node_id: "R_example".to_owned(),
        account: "example".to_owned(),
        release_id: 77,
        control_branch: "hive-control-run1".to_owned(),
    };
    if env::var("FAKE_GH_CASE").unwrap() == "publication" {
        return publication_outcomes(&host, &root);
    }
    let seed = "a".repeat(40);
    host.preflight(&seed, &seed).unwrap();
    for fault in [
        "wrong-tree",
        "truncated",
        "missing-path",
        "large-tree",
        "omit-file",
        "partial",
        "large-query",
    ] {
        fail(fault);
        assert!(host.preflight(&seed, &seed).is_err(), "{fault}");
        clear(fault);
    }
    for fault in ["null-file", "short-blob", "omit-file", "partial"] {
        fail(fault);
        assert!(host.preview_readme("Next").is_err(), "{fault}");
        clear(fault);
    }
    fail("merge");
    host.preflight(&seed, &seed).unwrap();
    host.preview_readme("First").unwrap();
    clear("merge");
    for endpoint in ["oversized", "failed", "malformed"] {
        let error = gh::get(endpoint).unwrap_err();
        assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        assert!(!error.to_string().contains("synthetic secret"));
    }
    assert_eq!(env::var("CLICOLOR_FORCE").unwrap(), "1");
    assert_eq!(env::var("NO_COLOR").unwrap(), "0");
    for bad in [
        Github {
            repo_id: 102,
            ..host.clone()
        },
        Github {
            node_id: "R_other".to_owned(),
            ..host.clone()
        },
        Github {
            account: "other".to_owned(),
            ..host.clone()
        },
        Github {
            repo: "example/a?x".to_owned(),
            ..host.clone()
        },
        Github {
            control_branch: "main".to_owned(),
            ..host.clone()
        },
    ] {
        assert!(bad.preflight(&seed, &seed).is_err());
    }
    for fault in ["public", "readonly", "immutable", "full", "unreadable"] {
        fail(fault);
        assert!(host.preflight(&seed, &seed).is_err());
        assert!(host.upload(TX, b"blocked").is_err());
        clear(fault);
    }
    assert!(!root.join("state").exists());

    fail("lost");
    let bytes = b"\x00\xff\n";
    let id = host.upload(TX, bytes).unwrap();
    assert_eq!(host.download(id).unwrap(), bytes);
    assert!(matches!(
        host.upload(TX, b"other").unwrap_err().code,
        ErrorCode::AlreadyExists
    ));
    assert!(host.download(id + 1).is_err());
    fail("corrupt");
    assert!(host.download(id).is_err());
    assert!(matches!(
        host.upload("0195f1b2-5000-7000-8000-000000000002", bytes)
            .unwrap_err()
            .code,
        ErrorCode::UnknownWriteOutcome
    ));
    clear("corrupt");

    fail("large-after");
    let offer = host.publish(&seed, b"offer").unwrap();
    host.preflight(&offer, &seed).unwrap();
    fail("null-file");
    assert!(host.preflight(&offer, &seed).is_err());
    assert!(host.chain(&seed).is_err());
    clear("null-file");
    assert!(host.publish(&seed, b"abort").is_err());
    fail("stale");
    assert!(matches!(
        host.publish(&offer, b"cancel").unwrap_err().code,
        ErrorCode::UnknownWriteOutcome
    ));
    clear("stale");
    fail("readonly");
    assert!(host.publish(&offer, b"cancel").is_err());
    clear("readonly");
    fail("full");
    let winner = host.publish(&offer, b"accept").unwrap();
    assert!(host.publish(&offer, b"cancel").is_err());
    fs::write(root.join("events"), "").unwrap();
    let chain = host.chain(&seed).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("events")).unwrap(),
        "query\nblob\nquery\nblob\n"
    );
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].body, b"offer");
    assert_eq!(chain[0].parent, seed);
    assert_eq!(chain[1].parent, offer);
    assert_eq!(chain[1].body, b"accept");
    assert_eq!(chain[1].oid, winner);
    assert!(host.chain(&"b".repeat(40)).is_err());
    fail("merge");
    assert!(host.chain(&seed).is_err());
    clear("merge");

    let (parent, preview) = host.preview_readme("First").unwrap();
    assert_eq!(preview, "First\n\nOriginal\n");
    let published = host.publish_readme(&parent, &preview).unwrap();
    assert!(host.publish_readme(&parent, "stale").is_err());
    let (next, text) = host.preview_readme("Next").unwrap();
    assert_eq!(next, published);
    assert_eq!(text, format!("Next\n\n{preview}"));
    let latest = host.publish_readme(&next, &text).unwrap();
    let prior = host.decision(latest, File::Readme).unwrap();
    assert_eq!(prior.body, text.as_bytes());
    assert!(host.chain(&winner).unwrap().is_empty());
    clear("lost");
    clear("full");
    checkpoint_pages(&host, &root, &winner);
    // Embedded asset metadata exceeds 1 MiB before the last upload.
    fail("almost-full");
    let last = host
        .upload("0195f1b2-5000-7000-8000-000000000003", bytes)
        .unwrap();
    assert_eq!(last, 1000);
    assert_eq!(host.download(last).unwrap(), bytes);
    assert!(matches!(
        host.preflight(&seed, &seed).unwrap_err().code,
        ErrorCode::ContextLimit
    ));
}

fn checkpoint_pages(host: &Github, root: &std::path::Path, anchor: &str) {
    assert!(host.checkpoint_prefix(anchor).unwrap().is_empty());
    let path = root.join("state");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut parent = anchor.to_owned();
    for index in 1..=65 {
        let id = format!("{index:040x}");
        state["commits"][&id] = json!([parent, File::Control.path(), format!("decision-{index}")]);
        parent = id;
    }
    state["tips"][&host.control_branch] = json!(parent);
    fs::write(path, state.to_string()).unwrap();
    fs::write(root.join("large-patch"), "").unwrap();
    let page = host.checkpoint_prefix(anchor).unwrap();
    assert_eq!(page.len(), 64);
    assert_eq!(page[0].parent, anchor);
    assert_eq!(page[0].body, b"decision-1");
    assert_eq!(page[63].body, b"decision-64");
    let next = &page[63].oid;
    let tail = host.checkpoint_prefix(next).unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(&tail[0].parent, next);
    assert_eq!(tail[0].oid, parent);
    assert_eq!(tail[0].body, b"decision-65");
    fs::remove_file(root.join("large-patch")).unwrap();

    for fault in ["gap", "short", "diverged", "merge", "reparent"] {
        fs::write(root.join(fault), "").unwrap();
        assert!(host.checkpoint_prefix(next).is_err(), "{fault}");
        fs::remove_file(root.join(fault)).unwrap();
    }
    fs::write(root.join("moved"), "").unwrap();
    assert!(matches!(
        host.checkpoint_prefix(next).unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));
    fs::remove_file(root.join("moved")).unwrap();
}

fn publication_outcomes(host: &Github, root: &std::path::Path) {
    let seed = "a".repeat(40);
    let initial = json!({
        "tips": {}, "commits": {&seed: ["", "README.md", "Original\n"]}, "assets": []
    });
    for readme in [false, true] {
        for lost in [false, true] {
            if lost {
                fs::write(root.join("lost"), "").unwrap();
            }
            for (faults, exit) in [
                (&["successor"][..], 8),
                (&["unchanged"], 8),
                (&["merge"], 8),
                (&["public-after"], 8),
                (&["hide-published"], 8),
                (&["move-after-blob"], 8),
                (&["competitor", "move-after-blob"], 8),
                (&["competitor"], 5),
                (&[], 0),
            ] {
                fs::write(root.join("events"), "").unwrap();
                fs::write(root.join("state"), initial.to_string()).unwrap();
                for fault in faults {
                    fs::write(root.join(fault), "").unwrap();
                }
                let result = if readme {
                    host.publish_readme(&seed, "approved")
                } else {
                    host.publish(&seed, b"approved")
                };
                let status = result.as_ref().err().map_or(0, |e| e.code.exit_status());
                assert_eq!(status, exit, "{faults:?} readme={readme} lost={lost}");
                let events = fs::read_to_string(root.join("events")).unwrap();
                assert_eq!(events.lines().filter(|&e| e == "mutation").count(), 1);
                let state: Value =
                    serde_json::from_slice(&fs::read(root.join("state")).unwrap()).unwrap();
                let branch = if readme { MAIN } else { &host.control_branch };
                let tip = &state["tips"][branch];
                if let Ok(commit) = result {
                    assert_eq!(&commit, tip);
                    assert_eq!(state["commits"][commit][2], "approved");
                } else if faults.contains(&"successor") {
                    let previous = &state["commits"][tip.as_str().unwrap()][0];
                    assert_eq!(state["commits"][previous.as_str().unwrap()][2], "approved");
                }
                for fault in faults {
                    fs::remove_file(root.join(fault)).unwrap();
                }
            }
            if lost {
                fs::remove_file(root.join("lost")).unwrap();
            }
        }
    }
    fs::write(root.join("events"), "").unwrap();
    assert!(matches!(
        host.publish(&"b".repeat(40), b"stale").unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));
    assert!(matches!(
        host.publish_readme(&seed, "stale").unwrap_err().code,
        ErrorCode::ConcurrentChange
    ));
    assert!(
        !fs::read_to_string(root.join("events"))
            .unwrap()
            .contains("mutation")
    );
}
