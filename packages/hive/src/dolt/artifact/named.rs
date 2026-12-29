//! Names belong to the immutable Task schema. Its zero-based positions are
//! unique even when the database collation folds two different names.
use serde::Serialize;

use super::{Scope, ScopeKind, verify_links};
use crate::dolt::{Snapshot, TASK_ARTIFACT_VERSION, is_uuid_v7};
use crate::error::{ErrorCode, HiveError};
use crate::task_schema::TaskSchema;

fn invalid_binding() -> HiveError {
    HiveError::new(
        ErrorCode::InvalidRecord,
        "The saved Task document does not match its schema, direct link or Artifact.",
    )
}

pub(in crate::dolt) fn schema(
    snapshot: &mut Snapshot,
    commit: &str,
    issue: &str,
) -> Result<Option<(TaskSchema, usize)>, HiveError> {
    let rows: Vec<(String, String)> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT issue_id, schema_json FROM task_schemas AS OF '{commit}' WHERE issue_id = ?"
            )
        },
        (issue,),
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [(owner, bytes)] if owner == issue => TaskSchema::from_snapshot(bytes.as_bytes())
            .map(|schema| Some((schema, bytes.len())))
            .map_err(|message| HiveError::new(ErrorCode::InvalidRecord, message)),
        _ => Err(invalid_binding()),
    }
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub(in crate::dolt) enum Document {
    Unwritten {
        name: String,
    },
    Bound {
        name: String,
        artifact_id: String,
        revision: String,
    },
    Restricted {
        name: String,
    },
}

/// Issue show selects the Issue only. Full context also verifies its owning
/// Area and optionally one Project before collecting work.
pub(in crate::dolt) fn documents(
    snapshot: &mut Snapshot,
    issue: &str,
    schema: &TaskSchema,
    area: Option<&str>,
    project: Option<&str>,
) -> Result<Option<Vec<Document>>, HiveError> {
    if snapshot.storage_schema_version < TASK_ARTIFACT_VERSION {
        return Ok(None);
    }
    let mut scopes = vec![Scope {
        kind: ScopeKind::Issue,
        id: issue,
    }];
    if let Some(id) = area {
        scopes.push(Scope {
            kind: ScopeKind::Area,
            id,
        });
    }
    if let Some(id) = project {
        scopes.push(Scope {
            kind: ScopeKind::Project,
            id,
        });
    }
    // A broken join must never turn a reserved slot into an invitation to create.
    let rows: Vec<(String, u16, String, Option<String>)> = snapshot.exec_rows(
        |commit| format!(
            "SELECT t.issue_id, t.document_index, t.artifact_id, a.revision
             FROM task_artifacts AS OF '{commit}' AS t
             LEFT JOIN artifact_issues AS OF '{commit}' AS l
               ON l.artifact_id = t.artifact_id AND l.issue_id = t.issue_id
               AND BINARY l.artifact_id = BINARY t.artifact_id AND BINARY l.issue_id = BINARY t.issue_id
             LEFT JOIN artifacts AS OF '{commit}' AS a
               ON a.id = l.artifact_id AND BINARY a.id = BINARY l.artifact_id
             WHERE t.issue_id = ? LIMIT ?"
        ),
        (issue, schema.artifacts.len() + 1),
    )?;
    let mut documents: Vec<_> = schema
        .artifacts
        .iter()
        .cloned()
        .map(|name| Document::Unwritten { name })
        .collect();
    for (owner, index, artifact_id, revision) in rows {
        if owner != issue || !is_uuid_v7(&artifact_id) {
            return Err(invalid_binding());
        }
        let Some(slot) = documents.get_mut(usize::from(index)) else {
            return Err(invalid_binding());
        };
        let Document::Unwritten { name } = slot else {
            return Err(invalid_binding());
        };
        let name = std::mem::take(name);
        let revision = revision
            .filter(|r| !r.trim().is_empty())
            .ok_or_else(invalid_binding)?;
        *slot = match verify_links(snapshot, &artifact_id, &scopes) {
            Ok(()) => Document::Bound {
                name,
                artifact_id,
                revision,
            },
            Err(e) if matches!(e.code, ErrorCode::Unauthorized) => Document::Restricted { name },
            Err(e) => return Err(e),
        };
    }
    Ok(Some(documents))
}

#[cfg(target_os = "linux")]
pub(in crate::dolt) fn select(
    snapshot: &mut Snapshot,
    issue: &str,
    name: &str,
) -> Result<u16, HiveError> {
    if snapshot.storage_schema_version < TASK_ARTIFACT_VERSION {
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            "Upgrade the stopped workspace to storage schema 4 before naming Artifacts.",
        ));
    }
    let head = snapshot.commit.clone();
    let index = schema(snapshot, &head, issue)?
        .and_then(|(s, _)| s.artifacts.iter().position(|n| n == name))
        .ok_or_else(|| {
            crate::dolt::writes::invalid(
                "Select an exact document name from the saved Task schema.",
            )
        })?;
    let index = u16::try_from(index).map_err(|_| invalid_binding())?;
    check_slot(snapshot, &head, issue, index, None)?;
    Ok(index)
}

#[cfg(target_os = "linux")]
pub(super) fn check_slot(
    snapshot: &mut Snapshot,
    commit: &str,
    issue: &str,
    index: u16,
    expected: Option<&str>,
) -> Result<(), HiveError> {
    let rows: Vec<(String, String)> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT issue_id, artifact_id FROM task_artifacts AS OF '{commit}'
             WHERE issue_id = ? AND document_index = ?"
            )
        },
        (issue, index),
    )?;
    match (expected, rows.as_slice()) {
        (None, []) => Ok(()),
        (Some(id), [(owner, artifact)]) if owner == issue && artifact == id => Ok(()),
        (None, [_]) => Err(HiveError::new(
            ErrorCode::RequestConflict,
            "This Task document is already bound. Edit the existing Artifact by ID and revision.",
        )),
        _ => Err(invalid_binding()),
    }
}

#[cfg(target_os = "linux")]
pub(super) fn name_at(
    snapshot: &mut Snapshot,
    commit: &str,
    issue: &str,
    index: u16,
) -> Result<String, HiveError> {
    schema(snapshot, commit, issue)?
        .and_then(|(s, _)| s.artifacts.into_iter().nth(usize::from(index)))
        .ok_or_else(invalid_binding)
}
