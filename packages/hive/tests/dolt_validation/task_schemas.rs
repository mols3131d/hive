use super::*;
use issue_show::check_issue_show;

pub(super) fn migration_sql(through: u32) -> String {
    let mut seed = String::new();
    for (version, sql) in [
        (
            2,
            include_str!("../../assets/schema/dolt/0002_project_slug.sql"),
        ),
        (
            3,
            include_str!("../../assets/schema/dolt/0003_task_schemas.sql"),
        ),
        (
            4,
            include_str!("../../assets/schema/dolt/0004_task_artifacts.sql"),
        ),
    ] {
        if version > through {
            break;
        }
        let digest = format!("{:x}", Sha256::digest(sql));
        seed.push_str(&format!(
            "\n{sql}\nINSERT INTO schema_migrations VALUES ({version}, '{digest}', UTC_TIMESTAMP(6));"
        ));
    }
    seed
}

#[test]
#[ignore = "requires the pinned Dolt binary at HIVE_DOLT_BIN"]
fn enforces_task_snapshot_bindings_and_rejects_unverified_ledgers() {
    let mut seed = seed_sql(CASE_INSENSITIVE);
    seed.push_str(&migration_sql(3));
    let fixture = Fixture::start_with_seed(&seed);
    let mut admin = fixture.connect(ADMIN);
    assert_eq!(
        fixture.check(0, &mut admin)["data"]["storage_schema_version"],
        3
    );

    let insert = "INSERT INTO task_schemas (issue_id, schema_json) VALUES (?, ?)";
    let sample = r#"{"name":"조사","artifacts":["findings.md"],"skills":["investigate","review"]}"#;
    for invalid in [
        "not json",
        "[]",
        r#"{"name":"x","artifacts":[],"installed":true}"#,
        r#"{"name":"x","artifacts":[],"skills":[],"disabled_skills":[]}"#,
        r#"{"name":"x","artifacts":"plan.md","skills":[]}"#,
    ] {
        assert!(
            admin.exec_drop(insert, (id(10), invalid)).is_err(),
            "{invalid}"
        );
    }
    assert!(admin.exec_drop(insert, (id(99), sample)).is_err());
    let maximum = sample.replace(
        "조사",
        &format!("조사{}", "x".repeat(65_535 - sample.len())),
    );
    assert_eq!(maximum.len(), 65_535);
    let above = maximum.replacen('x', "xx", 1);
    assert!(admin.exec_drop(insert, (id(10), above)).is_err());
    admin.exec_drop(insert, (id(10), &maximum)).unwrap();
    assert!(admin.exec_drop(insert, (id(10), sample)).is_err());
    admin.exec_drop(insert, (id(11), sample)).unwrap();
    commit(&mut admin);
    fixture.check(0, &mut admin);
    let rows: Vec<(String, String)> = admin
        .query("SELECT issue_id, schema_json FROM task_schemas ORDER BY issue_id")
        .unwrap();
    assert_eq!(rows, [(id(10), maximum), (id(11), sample.to_owned())]);

    let shown = check_issue_show(&fixture, &id(10), 0, &mut admin);
    assert_eq!(shown["data"]["task"]["schema"].to_string().len(), 65_535);

    let update = "UPDATE task_schemas SET schema_json = ? WHERE issue_id = ?";
    for invalid in [
        sample.replace("findings.md", "../findings.md"),
        sample.replace("investigate", "review"),
    ] {
        admin.exec_drop(update, (invalid, id(11))).unwrap();
        commit(&mut admin);
        let refused = check_issue_show(&fixture, &id(11), 4, &mut admin);
        assert_eq!(refused["error"]["code"], "INVALID_RECORD");
        assert_only_diagnostic(
            &fixture.check(4, &mut admin),
            "INVALID_TASK_SCHEMA",
            "task_schemas",
            &[&id(11)],
        );
    }
    admin.exec_drop(update, (sample, id(11))).unwrap();

    // Fill the first 256-row page. An imported orphan on the next page must
    // still be diagnosed even if the SQL foreign key was not enforced.
    let work = (100..354)
        .map(|n| format!(
            "('{}', {n}, '{}', 'Work', 'task', 'todo', 'v1', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
            id(n), id(2)
        ))
        .collect::<Vec<_>>()
        .join(",");
    admin.query_drop(format!(
        "INSERT INTO issues (id, number, area_id, title, type, status, revision, created_at, updated_at) VALUES {work}"
    )).unwrap();
    admin
        .query_drop("UPDATE workspace_counters SET next_value = 354")
        .unwrap();
    admin
        .exec_drop(
            "INSERT INTO task_schemas SELECT id, ? FROM issues WHERE number >= 100",
            (sample,),
        )
        .unwrap();
    commit(&mut admin);
    fixture.check(0, &mut admin);

    admin
        .query_drop("SET SESSION foreign_key_checks=0")
        .unwrap();
    admin
        .query_drop("SET SESSION dolt_force_transaction_commit=1")
        .unwrap();
    admin.exec_drop(insert, (id(999), sample)).unwrap();
    commit(&mut admin);
    assert_only_diagnostic(
        &fixture.check(4, &mut admin),
        "MISSING_REFERENCE",
        "task_schemas",
        &[&id(999)],
    );

    for change in [
        "INSERT INTO schema_migrations VALUES (4, REPEAT('0',64), UTC_TIMESTAMP(6))",
        "DELETE FROM schema_migrations WHERE version IN (3,4)",
    ] {
        admin.query_drop(change).unwrap();
        commit(&mut admin);
        assert_eq!(
            fixture.check(4, &mut admin)["error"]["code"],
            "SCHEMA_INCOMPATIBLE"
        );
    }
}
