use super::*;

const ID: &str = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6b";
const WAITING: &str = r#"{"phase":"waiting"}"#;
const OWNED: &str = r#"{"phase":"owned","nonce":1}"#;
const FROZEN: &str = r#"{"phase":"frozen","id":1}"#;
const OFFERED: &str = r#"{"phase":"offered","id":1}"#;
const RECEIVED: &str = r#"{"phase":"received","id":2}"#;
const ACCEPTING: &str = r#"{"phase":"accepting","id":2}"#;
const ACTIVATED: &str = r#"{"phase":"owned","nonce":2}"#;

fn read(id: &str) -> Result<Option<String>, HiveError> {
    Ok(super::read(id)?.map(|observation| observation.journal))
}

fn outgoing() -> OutgoingJournals {
    OutgoingJournals {
        frozen: FROZEN.into(),
        uploading: r#"{"phase":"uploading","id":1}"#.into(),
        publishing: r#"{"phase":"publishing","id":1}"#.into(),
        offered: OFFERED.into(),
        reopened: ACTIVATED.into(),
        cancelled: ACTIVATED.into(),
        waiting: WAITING.into(),
    }
}

fn incoming_journals() -> IncomingJournals {
    IncomingJournals {
        received: RECEIVED.into(),
        accepting: ACCEPTING.into(),
        activated: ACTIVATED.into(),
        waiting: WAITING.into(),
    }
}

fn sample_copy() -> Copy {
    Copy {
        root: r#"/tmp/한글 "name"\copy"#.to_owned(),
        inode: u64::MAX,
        pins: Pins {
            workspace_id: ID.to_owned(),
            policy_revision: "a".repeat(40),
            dolt_commit: "b".repeat(32),
            asset_git_commit: "c".repeat(40),
            projects: vec![json!({"id": ID, "slug":"project".repeat(9)})],
            conversations_sha256: Some("d".repeat(64)),
        },
    }
}

#[test]
fn capacity_checks_the_complete_v3_record_including_the_next_phase() {
    let copy = sample_copy();
    let journal = |phase: &str, extra: usize| {
        json!({"phase":phase, "root": copy.root, "padding": "x".repeat(extra)}).to_string()
    };
    let encoded = |access, journal: &str| Enrolled::new(ID, access, journal).unwrap().bytes();
    let size = encoded(Access::Incoming(copy.clone()), &journal("received", 0))
        .unwrap()
        .len();
    let extra = MAX_FILE_BYTES - size;
    for delta in [0, 1] {
        let incoming = IncomingJournals {
            received: journal("received", extra - delta),
            accepting: journal("accepting", extra - delta),
            ..incoming_journals()
        };
        assert_eq!(
            encoded(Access::Incoming(copy.clone()), &incoming.received)
                .unwrap()
                .len(),
            65536 - delta
        );
        let accepting = encoded(Access::Incoming(copy.clone()), &incoming.accepting);
        if delta == 0 {
            assert!(matches!(
                accepting.unwrap_err().code,
                ErrorCode::ContextLimit
            ));
            assert!(matches!(
                copy.check_incoming(&incoming).unwrap_err().code,
                ErrorCode::ContextLimit
            ));
        } else {
            assert_eq!(accepting.unwrap().len(), 65536);
            copy.check_incoming(&incoming).unwrap();
        }
    }
    let outgoing = OutgoingJournals {
        uploading: journal("uploading", extra),
        publishing: journal("publishing", extra + 1),
        ..outgoing()
    };
    assert!(encoded(Access::Frozen(copy.clone()), &outgoing.uploading).is_ok());
    assert!(matches!(
        copy.check_outgoing(&outgoing).unwrap_err().code,
        ErrorCode::ContextLimit
    ));
}

#[test]
fn legacy_readers_cannot_open_enrolled_state_and_corrupt_journals_fail_closed() {
    let entry = Enrolled::new(ID, Access::Reserved, WAITING).unwrap();
    let bytes = entry.bytes().unwrap();
    assert!(serde_json::from_slice::<Registration>(&bytes).is_err());
    let mut edited: Enrolled = serde_json::from_slice(&bytes).unwrap();
    edited.journal = OWNED.to_owned();
    assert!(edited.validate(ID).is_err());
    assert!(Enrolled::new(ID, Access::Reserved, "null").is_err());
    let oversized = json!({"data":"x".repeat(MAX_FILE_BYTES)}).to_string();
    assert!(
        Enrolled::new(ID, Access::Reserved, &oversized)
            .unwrap()
            .bytes()
            .is_err()
    );
}

// Spawn a fresh test process to avoid changing HOME or XDG in another test.
fn isolated(name: &str, dolt: bool, check: impl FnOnce(&Path)) {
    if std::env::var_os("HIVE_TRANSFER_TEST").as_deref() == Some(OsStr::new(name)) {
        check(&std::env::current_dir().unwrap());
        eprintln!("completed {name}");
        return;
    }
    let tmp = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let mut path = std::env::var_os("PATH").unwrap();
    if dolt {
        let bin = PathBuf::from(std::env::var_os("HIVE_DOLT_BIN").expect("set HIVE_DOLT_BIN"));
        assert!(bin.is_absolute() && bin.is_file());
        path = std::env::join_paths(
            std::iter::once(bin.parent().unwrap().to_path_buf())
                .chain(std::env::split_paths(&path)),
        )
        .unwrap();
    }
    // libtest omits the crate name and exits successfully even for zero matches.
    let (_, module) = module_path!().split_once("::").unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::{name}"),
            "--include-ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("HIVE_TRANSFER_TEST", name)
        .env("HOME", tmp.path())
        .env("PATH", path)
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    let marker = format!("completed {name}");
    assert!(
        result.status.success() && stderr.lines().any(|line| line == marker),
        "Expected {name} to finish in isolation.\n{}\n{stderr}",
        String::from_utf8_lossy(&result.stdout)
    );
}

#[test]
fn reserve_and_recover() {
    isolated("reserve_and_recover", false, |_| {
        assert_eq!(read(ID).unwrap(), None);
        reserve(ID, WAITING).unwrap();
        assert!(reserve(ID, OWNED).is_err());
        let locked = Locked::open(ID).unwrap();
        assert!(matches!(
            advance(ID, WAITING, RECEIVED).unwrap_err().code,
            ErrorCode::LockBusy
        ));
        write_new(&locked.state, STAGED, b"interrupted").unwrap();
        drop(locked);
        assert_eq!(read(ID).unwrap().as_deref(), Some(WAITING));
        assert!(advance(ID, OWNED, RECEIVED).is_err());
        advance(ID, WAITING, RECEIVED).unwrap();
        assert!(advance(ID, WAITING, OWNED).is_err());
        assert_eq!(read(ID).unwrap().as_deref(), Some(RECEIVED));
    });
}

#[test]
fn status_requires_the_same_registration_and_expected_access() {
    isolated(
        "status_requires_the_same_registration_and_expected_access",
        false,
        |_| {
            reserve(ID, WAITING).unwrap();
            let copy = sample_copy();
            let replace = |access, journal| {
                Locked::open(ID)
                    .unwrap()
                    .replace(ID, access, journal)
                    .unwrap();
            };
            let observe = || super::read(ID).unwrap().unwrap();
            for access in [
                Access::Reserved,
                Access::Frozen(copy.clone()),
                Access::Incoming(copy.clone()),
            ] {
                replace(access, WAITING);
                assert_eq!(
                    observe_status(ID, &observe(), RequiredAccess::Waiting).unwrap(),
                    None
                );
            }
            replace(Access::Incoming(copy.clone()), RECEIVED);
            let prior = observe();
            // No on-disk copy exists. Status reports the stored preview only.
            assert_eq!(
                observe_status(ID, &prior, RequiredAccess::Incoming).unwrap(),
                Some(copy.pins.clone())
            );
            assert!(matches!(
                observe_status(ID, &prior, RequiredAccess::Frozen)
                    .unwrap_err()
                    .code,
                ErrorCode::AuthorityUnverified
            ));
            let mut changed = copy.clone();
            changed.inode -= 1;
            replace(Access::Incoming(changed), RECEIVED);
            assert!(matches!(
                observe_status(ID, &prior, RequiredAccess::Incoming)
                    .unwrap_err()
                    .code,
                ErrorCode::ConcurrentChange
            ));
            replace(Access::Active(copy.clone()), OWNED);
            let prior = observe();
            replace(Access::Frozen(copy.clone()), FROZEN);
            replace(Access::Active(copy), ACTIVATED);
            assert!(matches!(
                observe_status(ID, &prior, RequiredAccess::Active)
                    .unwrap_err()
                    .code,
                ErrorCode::ConcurrentChange
            ));
        },
    );
}

#[test]
fn status_distinguishes_contention_replacement_and_corruption() {
    isolated(
        "status_distinguishes_contention_replacement_and_corruption",
        false,
        |base| {
            reserve(ID, WAITING).unwrap();
            let observe = || super::read(ID).unwrap().unwrap();
            let status = |prior: &Observation| observe_status(ID, prior, RequiredAccess::Waiting);
            let prior = observe();
            let locked = Locked::open(ID).unwrap();
            let path = locked.state.path.clone();
            write_new(&locked.state, STAGED, b"interrupted").unwrap();
            assert!(matches!(
                status(&prior).unwrap_err().code,
                ErrorCode::LockBusy
            ));
            drop(locked);
            assert_eq!(status(&prior).unwrap(), None);
            assert!(path.join(STAGED).exists());
            let prior = observe();
            assert!(!path.join(STAGED).exists());

            // Keep the registration and lock inodes but replace the UUID directory.
            let old = base.join("prior");
            fs::rename(&path, &old).unwrap();
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
            for name in ["lock", NAME] {
                fs::rename(old.join(name), path.join(name)).unwrap();
            }
            assert!(matches!(
                status(&prior).unwrap_err().code,
                ErrorCode::AuthorityUnverified
            ));
            let prior = observe();
            fs::rename(path.join("lock"), old.join("lock")).unwrap();
            fs::copy(old.join("lock"), path.join("lock")).unwrap();
            assert!(matches!(
                status(&prior).unwrap_err().code,
                ErrorCode::AuthorityUnverified
            ));

            let prior = observe();
            let mut entry: Enrolled =
                serde_json::from_slice(&fs::read(path.join(NAME)).unwrap()).unwrap();
            entry.checksum.clear();
            fs::write(path.join(NAME), entry.bytes().unwrap()).unwrap();
            assert!(matches!(
                status(&prior).unwrap_err().code,
                ErrorCode::AuthorityUnverified
            ));
        },
    );
}

fn blocked(root: &Path) {
    let options = CommonOptions {
        workspace: Some(root.to_owned()),
        work_root: None,
        project: None,
        format: None,
    };
    for command in [
        WorkspaceCommand::MigrateProjectSlugs,
        WorkspaceCommand::MigrateTaskSchemas,
        WorkspaceCommand::MigrateTaskArtifacts,
        WorkspaceCommand::Recover {
            previous_boot: false,
            dolt_bin: Some("/unused".into()),
        },
        WorkspaceCommand::Recover {
            previous_boot: true,
            dolt_bin: None,
        },
        WorkspaceCommand::Start {
            dolt_bin: "/unused".into(),
            port: "65432".into(),
        },
    ] {
        let failure = run(&options, &command, &mut Format::default(), |_, _, _| {
            Ok(|_: &mut Snapshot| Ok("unused"))
        })
        .unwrap_err();
        assert!(
            matches!(failure.code, ErrorCode::AuthorityUnverified),
            "{failure}"
        );
    }
    assert!(backup(&options, &root.join("unused"), &mut Format::default()).is_err());
}

#[test]
#[ignore = "requires pinned Dolt, Git and a local filesystem"]
fn frozen_restart_and_return() {
    isolated("frozen_restart_and_return", true, |base| {
        let root = base.join("source");
        let target = base.join("return");
        let destination = base.join("backup");
        fs::create_dir(&root).unwrap();
        let init = crate::workspace::init::run(&root, true).unwrap();
        let id = init["workspace_id"].as_str().unwrap();
        enroll(id, &root, OWNED).unwrap();
        let state = lookup_state(id, None).unwrap().unwrap();
        assert!(
            serde_json::from_slice::<Registration>(&fs::read(at(&state, NAME)).unwrap()).is_err()
        );
        let pins = preview(&root, OWNED, &outgoing()).unwrap();
        assert_eq!(pins.dolt_commit, init["db_commit"]);
        assert!(pins.conversations_sha256.is_none());
        write_new(&state, "pending-request.json", b"interrupted").unwrap();
        assert!(freeze(&root, OWNED, FROZEN, &destination, &pins, &outgoing()).is_err());
        fs::remove_file(at(&state, "pending-request.json")).unwrap();
        assert_eq!(read(id).unwrap().as_deref(), Some(OWNED));
        let mut stale = pins.clone();
        stale.projects.push(json!({"id":"stale"}));
        assert!(freeze(&root, OWNED, FROZEN, &destination, &stale, &outgoing()).is_err());
        assert_eq!(read(id).unwrap().as_deref(), Some(OWNED));

        let oversized = OutgoingJournals {
            offered: json!({"large": "x".repeat(MAX_FILE_BYTES)}).to_string(),
            ..outgoing()
        };
        assert!(preview(&root, ACTIVATED, &outgoing()).is_err());
        let error = freeze(&root, OWNED, FROZEN, &destination, &pins, &oversized).unwrap_err();
        assert!(matches!(error.code, ErrorCode::ContextLimit));
        assert_eq!(read(id).unwrap().as_deref(), Some(OWNED));
        assert!(!destination.exists());

        // A refused backup destination occurs after the durable write fence.
        assert!(freeze(&root, OWNED, FROZEN, base, &pins, &outgoing()).is_err());
        assert_eq!(read(id).unwrap().as_deref(), Some(FROZEN));
        blocked(&root);
        assert!(reopen(&root, OFFERED, OWNED).is_err());
        assert!(activate(&root, FROZEN, OWNED).is_err());
        let dirty = root.join("assets/untracked");
        fs::write(&dirty, b"changed").unwrap();
        assert!(reopen(&root, FROZEN, OWNED).is_err());
        fs::remove_file(dirty).unwrap();
        reopen(&root, FROZEN, ACTIVATED).unwrap();
        assert_eq!(preview(&root, ACTIVATED, &outgoing()).unwrap(), pins);

        let retry = r#"{"phase":"frozen","id":2}"#;
        assert!(freeze(&root, ACTIVATED, retry, base, &pins, &outgoing()).is_err());
        // A pre-existing freeze is recoverable without a new capacity probe.
        freeze(&root, retry, retry, &destination, &pins, &oversized).unwrap();
        advance(id, retry, OFFERED).unwrap();
        let restore = |path: &Path| {
            crate::workspace::restore::handoff(
                &destination,
                path,
                Receive {
                    expected: OFFERED.to_owned(),
                    access: RequiredAccess::Frozen,
                    journals: incoming_journals(),
                },
            )
        };
        let published = restore(&target).unwrap();
        assert_eq!(restored(&published).unwrap(), &pins);
        assert!(restore(&root).is_err());
        // A new restore with the same commits and projects is
        // still a different directory. Neither recheck may accept it.
        let original = base.join("original");
        fs::rename(&target, &original).unwrap();
        crate::workspace::restore::run(&destination, &target).unwrap();
        assert!(restored(&published).is_err());
        assert!(incoming(&published, RECEIVED).is_err());
        assert_eq!(read(id).unwrap().as_deref(), Some(OFFERED));
        let replacement = base.join("replacement");
        fs::rename(&target, &replacement).unwrap();
        fs::rename(&original, &target).unwrap();
        incoming(&published, RECEIVED).unwrap();
        // A second request that started from OFFERED cannot publish after
        // this request registered its copy.
        let late = base.join("late");
        assert!(restore(&late).is_err());
        assert!(!late.exists());
        assert!(replacement.join("db").is_dir());
        blocked(&target);
        assert!(reopen(&root, OFFERED, ACTIVATED).is_err());
        let dirty = target.join("assets/untracked");
        fs::write(&dirty, b"changed").unwrap();
        assert_eq!(incoming_pins(id, RECEIVED).unwrap(), pins);
        assert!(incoming_pins(id, OFFERED).is_err());
        assert!(advance(id, RECEIVED, ACCEPTING).is_err());
        fs::remove_file(&dirty).unwrap();
        advance(id, RECEIVED, ACCEPTING).unwrap();
        assert!(activate(&root, ACCEPTING, ACTIVATED).is_err());
        fs::write(&dirty, b"changed").unwrap();
        assert!(activate(&target, ACCEPTING, ACTIVATED).is_err());
        fs::remove_file(&dirty).unwrap();
        activate(&target, ACCEPTING, ACTIVATED).unwrap();
        assert!(activate(&target, ACCEPTING, ACTIVATED).is_err());
        assert!(incoming_pins(id, ACTIVATED).is_err());
        blocked(&root);
        assert_eq!(preview(&target, ACTIVATED, &outgoing()).unwrap(), pins);
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git and a local filesystem"]
fn unexpected_table_blocks_offline_verification() {
    isolated(
        "unexpected_table_blocks_offline_verification",
        true,
        |base| {
            let scratch = File::open(base).unwrap();
            let installed = Installed::check(&scratch).unwrap();
            let db = base.join("store");
            fs::create_dir(&db).unwrap();
            installed.initialize_db(&db, ID).unwrap();
            installed
                .dolt(
                    &db,
                    &["sql", "-q", "CREATE TABLE unexpected (id INT PRIMARY KEY)"],
                    None,
                )
                .unwrap();
            installed
                .dolt(&db, &["commit", "-Am", "synthetic extra table"], None)
                .unwrap();

            let error =
                verify_db(&installed, &db, ID, crate::dolt::STORAGE_SCHEMA_VERSION).unwrap_err();
            assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
            assert!(error.to_string().contains("table count"), "{error}");
        },
    );
}

#[test]
#[ignore = "requires pinned Dolt, Git and a local filesystem"]
fn retained_history() {
    isolated("retained_history", true, |base| {
        let scratch = File::open(base).unwrap();
        let installed = Installed::check(&scratch).unwrap();
        for (index, change) in [
            "UPDATE issues SET title='Edited'",
            "UPDATE issues SET number=2",
            "DELETE FROM issues",
            "UPDATE operation_receipts SET result_json='{\"edited\":true}'",
            "DELETE FROM operation_receipts",
            "UPDATE workspace_counters SET next_value=2",
            // The diff looks complete and empty, but SHOW WARNINGS marks a gap.
            "RENAME TABLE operation_receipts TO old_receipts;
             CALL DOLT_COMMIT('-Am', 'interrupt history');
             CREATE TABLE operation_receipts LIKE old_receipts;
             DROP TABLE old_receipts",
        ]
        .into_iter()
        .enumerate()
        {
            let db = base.join(format!("store{index}"));
            fs::create_dir(&db).unwrap();
            installed.initialize_db(&db, ID).unwrap();
            let commit = |sql: &str| {
                installed.dolt(&db, &["sql", "-q", sql], None).unwrap();
                installed
                    .dolt(&db, &["commit", "-Am", "synthetic"], None)
                    .unwrap();
            };
            commit(&format!(
                "INSERT INTO areas (id,slug,name,revision) VALUES ('{ID}','sample','Sample','{ID}');
                 INSERT INTO issues (id,number,area_id,title,type,status,revision,created_at,updated_at)
                 VALUES ('{ID}',1,'{ID}','Sample','task','backlog','{ID}',NOW(),NOW());
                 UPDATE workspace_counters SET next_value=3;
                 INSERT INTO operation_receipts VALUES
                 ('{ID}','synthetic',REPEAT('a',64),'sample','sample','{{}}',DOLT_HASHOF('HEAD'),'{{}}',NOW());"
            ));
            commit(change);
            let head = crate::dolt::offline_maintenance::store_revisions(&installed, &db)
                .unwrap()
                .head;
            let result =
                crate::dolt::offline_maintenance::verify_transfer_history(&installed, &db, &head);
            if index == 0 {
                result.unwrap();
            } else {
                let error = result.unwrap_err();
                assert!(
                    matches!(error.code, ErrorCode::AuthorityUnverified),
                    "{change}: {error}"
                );
            }
        }
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git and a local filesystem"]
fn typed_receipts_before_enrollment() {
    isolated("typed_receipts_before_enrollment", true, |base| {
        let scratch = File::open(base).unwrap();
        let installed = Installed::check(&scratch).unwrap();
        let issue = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6c";
        let revision = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6d";
        let request = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6e";
        for case in ["valid", "empty", "missing-effect", "withdrawn", "unknown"] {
            let root = base.join(case);
            fs::create_dir(&root).unwrap();
            let init = crate::workspace::init::run(&root, true).unwrap();
            let id = init["workspace_id"].as_str().unwrap();
            let db = root.join("db");
            let commit = |sql: &str| {
                installed.dolt(&db, &["sql", "-q", sql], None).unwrap();
                installed
                    .dolt(&db, &["commit", "-Am", "synthetic"], None)
                    .unwrap();
            };
            commit(&format!(
                "INSERT INTO areas (id,slug,name,revision) VALUES ('{ID}','sample','Sample','{revision}')"
            ));
            let operation = if case == "unknown" {
                "issue.unknown"
            } else {
                "issue.create"
            };
            let request_body = json!([1, operation, id, ID, "sample", "task", "Sample", null]);
            let fingerprint = format!("{:x}", Sha256::digest(request_body.to_string()));
            let mut evidence = json!({
                "version":1,"operation":operation,"workspace_id":id,"area_id":ID,
                "request_id":request,"fingerprint":fingerprint,"actor_ref":"sample",
                "authorization_ref":"approval","evidence_id":"example","revision":"rev",
                "source_ref":"source","issuer_ref":"issuer","withdrawn":case=="withdrawn",
                "valid_from":"2025-01-01T00:00:00Z","expires_at":"2027-01-01T00:00:00Z"
            });
            let mut result = json!({"version":1,"area_id":ID,"issue_id":issue,"number":1,"issue_revision":revision});
            if case == "empty" {
                result = json!({});
                evidence = json!({});
            }
            let change = if matches!(case, "empty" | "missing-effect") {
                String::new()
            } else {
                format!("INSERT INTO issues (id,number,area_id,title,type,status,revision,created_at,updated_at)
                         VALUES ('{issue}',1,'{ID}','Sample','task','backlog','{revision}','2026-01-01','2026-01-01');
                         UPDATE workspace_counters SET next_value=2;")
            };
            commit(&format!("{change}
                INSERT INTO operation_receipts VALUES ('{request}','{operation}','{fingerprint}','sample',
                    'approval','{evidence}',DOLT_HASHOF('HEAD'),'{result}','2026-01-01');"));
            if case == "valid" {
                // A later title change must not invalidate the original fingerprint.
                commit("UPDATE issues SET title='Later title'");
            }
            let outcome = enroll(id, &root, OWNED);
            if case == "valid" {
                outcome.unwrap();
                assert_eq!(read(id).unwrap().as_deref(), Some(OWNED));
            } else {
                let error = outcome.unwrap_err();
                assert!(
                    matches!(error.code, ErrorCode::AuthorityUnverified),
                    "{case}: {error}"
                );
                assert_eq!(read(id).unwrap(), None);
            }
            assert!(
                fs::read_to_string("/proc/thread-self/children")
                    .unwrap()
                    .trim()
                    .is_empty()
            );
        }
    });
}

#[test]
#[ignore = "requires pinned Dolt, Git and a local filesystem"]
fn historical_registry_receipts_before_enrollment() {
    isolated(
        "historical_registry_receipts_before_enrollment",
        true,
        |base| {
            let scratch = File::open(base).unwrap();
            let installed = Installed::check(&scratch).unwrap();
            let registered = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6c";
            let retired = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6d";
            let register = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6e";
            let retire = "0195f1b2-3c4d-7e8f-9a0b-1c2d3e4f5a6f";
            for case in ["valid", "wrong-name", "unreconciled", "wrong-time"] {
                let root = base.join(case);
                fs::create_dir(&root).unwrap();
                let init = crate::workspace::init::run(&root, true).unwrap();
                let id = init["workspace_id"].as_str().unwrap();
                let asset = init["asset_commit"].as_str().unwrap();
                let db = root.join("db");
                let head = || {
                    crate::dolt::offline_maintenance::store_revisions(&installed, &db)
                        .unwrap()
                        .head
                };

                // Reproduce each original effect and its receipt in the same commit.
                let commit = |request: &str,
                              operation: &str,
                              body: Value,
                              mut evidence: Value,
                              result: Value,
                              change: String| {
                    let fingerprint = format!("{:x}", Sha256::digest(body.to_string()));
                    let common = json!({
                        "version": 1, "operation": operation, "workspace_id": id, "request_id": request,
                        "fingerprint": fingerprint, "actor_ref": "sample", "authorization_ref": "approval",
                        "evidence_id": "fixture", "revision": "rev", "source_ref": "source",
                        "issuer_ref": "issuer", "withdrawn": false,
                        "valid_from": "2025-01-01T00:00:00Z", "expires_at": "2027-01-01T00:00:00Z"
                    });
                    evidence
                        .as_object_mut()
                        .unwrap()
                        .extend(common.as_object().unwrap().clone());
                    let sql = format!(
                        "{change};
                    INSERT INTO operation_receipts VALUES
                    ('{request}','{operation}','{fingerprint}','sample','approval',
                     '{evidence}',DOLT_HASHOF('HEAD'),'{result}','2026-01-01')"
                    );
                    installed.dolt(&db, &["sql", "-q", &sql], None).unwrap();
                    installed
                        .dolt(&db, &["commit", "-Am", operation], None)
                        .unwrap();
                };
                let name = if case == "wrong-name" {
                    "Changed"
                } else {
                    "Sample"
                };
                commit(
                    register,
                    "bot.register",
                    json!([1, "bot.register", id, "sample", "fixture", "Sample", asset]),
                    json!({"asset_revision": asset}),
                    json!({"version": 1, "bot_id": ID, "bot_revision": registered, "asset_revision": asset}),
                    format!(
                        "INSERT INTO bots VALUES ('{ID}','fixture','{name}','{registered}',NULL)"
                    ),
                );
                let prior = head();
                let observed = "2025-12-31T00:00:00Z";
                let reconciled = case != "unreconciled";
                let date = if case == "wrong-time" {
                    "2026-01-02"
                } else {
                    "2026-01-01"
                };
                commit(
                    retire,
                    "bot.retire",
                    json!([
                        1,
                        "bot.retire",
                        id,
                        "sample",
                        ID,
                        registered,
                        prior,
                        reconciled,
                        "stop",
                        observed
                    ]),
                    json!({
                        "expected_bot_revision": registered, "reviewer_ref": "reviewer", "reviewed_at": observed,
                        "execution": {"bot_id": ID, "db_commit": prior, "reconciled": reconciled,
                                      "source_ref": "stop", "observed_at": observed}
                    }),
                    json!({"version": 1, "bot_id": ID, "bot_revision": retired}),
                    format!(
                        "UPDATE bots SET revision='{retired}', retired_at='{date}' WHERE id='{ID}'"
                    ),
                );
                let original = head();
                let result = enroll(id, &root, OWNED);
                if case == "valid" {
                    result.unwrap();
                    assert_eq!(read(id).unwrap().as_deref(), Some(OWNED));
                } else {
                    let error = result.unwrap_err();
                    assert!(
                        matches!(error.code, ErrorCode::AuthorityUnverified),
                        "{case}: {error}"
                    );
                    assert_eq!(read(id).unwrap(), None);
                }
                assert_eq!(head(), original, "{case}");
            }
        },
    );
}

pub(crate) fn registration_fixture(
    pins: &Pins,
    root: &str,
    journal: &str,
    mode: RequiredAccess,
) -> Vec<u8> {
    let copy = Copy {
        root: root.into(),
        inode: 42,
        pins: pins.clone(),
    };
    let access = match mode {
        RequiredAccess::Active => Access::Active(copy),
        RequiredAccess::Waiting => Access::Reserved,
        RequiredAccess::Incoming => Access::Incoming(copy),
        RequiredAccess::Frozen => Access::Frozen(copy),
    };
    Enrolled::new(&pins.workspace_id, access, journal)
        .unwrap()
        .bytes()
        .unwrap()
}
