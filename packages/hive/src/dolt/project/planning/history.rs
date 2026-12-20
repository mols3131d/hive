use serde_json::json;

use crate::dolt::receipt_history::{HistoricalReceipt, verify_delta};
use crate::dolt::writes::VerifiedReceipt;

use super::*;

pub(in crate::dolt) struct ScopedProject {
    result: ResultRow<Option<()>>,
    slug_assignment: Option<SlugAssignment>,
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    kind: Kind,
    request: &str,
    area: Option<&str>,
    project: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedProject, HiveError> {
    let (result, evidence): (ResultRow<Option<()>>, Evidence<Option<()>>) =
        read_receipt(snapshot, kind, request, project, actor, receipt)?;
    match (kind, &evidence.slug_assignment, &result.slug) {
        (Kind::ProjectCreate, None, None) if area.is_none() => {}
        (Kind::ProjectSetSlug, Some(assignment), Some(slug))
            if area.is_none()
                && assignment.valid()
                && assignment.project_id == result.project_id
                && assignment.expected_project_revision != result.project_revision
                && &assignment.slug == slug => {}
        _ => return Err(workflow::unverified()),
    }
    Ok(ScopedProject {
        result,
        slug_assignment: evidence.slug_assignment,
    })
}

pub(super) fn read_receipt<M: serde::de::DeserializeOwned, R: serde::de::DeserializeOwned>(
    snapshot: &Snapshot,
    kind: Kind,
    request: &str,
    project: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<(ResultRow<R>, Evidence<M>), HiveError> {
    let result: ResultRow<R> =
        serde_json::from_str(&receipt.result).map_err(|_| workflow::unverified())?;
    let evidence: Evidence<M> =
        serde_json::from_str(&receipt.workflow_evidence).map_err(|_| workflow::unverified())?;
    if result.version != 1
        || !is_uuid_v7(&result.project_id)
        || !is_uuid_v7(&result.project_revision)
        || project.is_some_and(|id| id != result.project_id)
        || receipt.kind != kind.name()
        || evidence.operation != receipt.kind
        || receipt.actor_ref != actor
        || evidence.authorization_ref != receipt.authorization_ref
        || !workflow::parse_time(&receipt.created_at).is_some_and(|created| {
            evidence.verifies(
                &snapshot.workspace_id,
                actor,
                request,
                &receipt.fingerprint,
                created,
            )
        })
    {
        return Err(workflow::unverified());
    }
    Ok((result, evidence))
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    scoped: ScopedProject,
) -> Result<VerifiedReceipt, HiveError> {
    // The receipt introduction verifier validated both commit hashes.
    let base = &receipt.base_commit;
    let result = &scoped.result;
    let expected = if let Some(assignment) = scoped.slug_assignment {
        verify_slug_assignment(snapshot, base, introduced, result, &assignment)?;
        if Intent::SetSlug(assignment).fingerprint(&snapshot.workspace_id, &receipt.actor_ref)
            != receipt.fingerprint
        {
            return Err(workflow::unverified());
        }
        &[("operation_receipts", 1, 0, 0), ("projects", 0, 0, 1)][..]
    } else {
        let prior: Vec<String> = snapshot.exec_rows(
            |_| format!("SELECT id FROM projects AS OF '{base}' WHERE id = ? LIMIT 1"),
            (&result.project_id,),
        )?;
        let slug_guard = if has_slug_column_at(snapshot, introduced)? {
            "AND slug IS NULL"
        } else {
            ""
        };
        let rows: Vec<String> = snapshot.exec_rows(
            |_| {
                format!(
                    "SELECT name FROM projects AS OF '{introduced}'
                 WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?
                 AND CAST(status AS BINARY) = 'active' AND description IS NULL {slug_guard} LIMIT 2"
                )
            },
            (&result.project_id, &result.project_revision),
        )?;
        let [name] = rows.as_slice() else {
            return Err(workflow::unverified());
        };
        if !prior.is_empty()
            || !valid_title(name)
            || Intent::Create(name).fingerprint(&snapshot.workspace_id, &receipt.actor_ref)
                != receipt.fingerprint
        {
            return Err(workflow::unverified());
        }
        &[("operation_receipts", 1, 0, 0), ("projects", 1, 0, 0)][..]
    };
    verify_delta(&mut snapshot.connection, base, introduced, expected)?;
    Ok(VerifiedReceipt {
        result: json!(result),
        scope: json!({"project_id": result.project_id, "area_id": null, "issue_id": null}),
    })
}

fn verify_slug_assignment(
    snapshot: &mut Snapshot,
    base: &str,
    introduced: &str,
    result: &ResultRow<Option<()>>,
    assignment: &SlugAssignment,
) -> Result<(), HiveError> {
    let rows: Vec<bool> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT b.slug IS NULL AND a.slug = ?
                 AND CAST(b.revision AS BINARY) = ? AND CAST(a.revision AS BINARY) = ?
                 AND CAST(b.name AS BINARY) = CAST(a.name AS BINARY)
                 AND (CAST(b.description AS BINARY) <=> CAST(a.description AS BINARY))
                 AND CAST(b.status AS BINARY) = CAST(a.status AS BINARY)
             FROM projects AS OF '{base}' b JOIN projects AS OF '{introduced}' a
                 ON CAST(b.id AS BINARY) = CAST(a.id AS BINARY)
             WHERE CAST(b.id AS BINARY) = ? LIMIT 2"
            )
        },
        (
            &assignment.slug,
            &assignment.expected_project_revision,
            &result.project_revision,
            &result.project_id,
        ),
    )?;
    if rows == [true] {
        Ok(())
    } else {
        Err(workflow::unverified())
    }
}

pub(super) fn has_slug_column_at(snapshot: &mut Snapshot, commit: &str) -> Result<bool, HiveError> {
    if snapshot.storage_schema_version != PROJECT_SLUG_SCHEMA_VERSION {
        return Ok(false);
    }
    // A pre-0002 receipt must remain verifiable without reading the new column.
    let rows: Vec<bool> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations AS OF '{commit}' WHERE version = ?)"
            )
        },
        (PROJECT_SLUG_SCHEMA_VERSION,),
    )?;
    match rows.as_slice() {
        [has_slug] => Ok(*has_slug),
        _ => Err(workflow::unverified()),
    }
}
