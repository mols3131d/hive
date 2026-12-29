//! Replay, confirmation and recovery use the same proof of the introducing edge.

use super::*;
use crate::dolt::{
    receipt_history::{HistoricalReceipt, valid_sha256, verify_delta},
    scope::require_active_area_at,
    writes::VerifiedReceipt,
};
use crate::error::pending_commit_uncertain;

pub(super) struct Artifact {
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) revision: String,
    pub(super) hash: String,
    author: String,
    source: Option<String>,
    created: String,
    updated: String,
}

impl Artifact {
    pub(super) fn read(
        snapshot: &mut Snapshot,
        commit: &str,
        id: &str,
    ) -> Result<Option<Self>, HiveError> {
        // Both revisions come from a verified snapshot or receipt edge.
        type Row = (
            String,
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            bool,
        );
        let rows: Vec<Row> = snapshot.exec_rows(
            |_| format!(
            "SELECT kind, title, revision,
             CASE WHEN OCTET_LENGTH(body) <= ? THEN LOWER(SHA2(CAST(body AS BINARY), 256)) ELSE '' END,
             author_ref, source_ref, DATE_FORMAT(created_at,'%Y-%m-%dT%H:%i:%s.%fZ'),
             DATE_FORMAT(substantive_updated_at,'%Y-%m-%dT%H:%i:%s.%fZ'),
             archived_at IS NULL AND archive_reason IS NULL
             FROM artifacts AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"),
             (MAX_BODY_BYTES, id),
        )?;
        if rows.is_empty() {
            return Ok(None);
        }
        let [(kind, title, revision, hash, author, source, created, updated, active)] =
            <[Row; 1]>::try_from(rows).map_err(|_| workflow::unverified())?;
        if !active
            || !is_artifact_kind(&kind)
            || !valid_title(&title)
            || !valid_revision(&revision)
            || !valid_sha256(&hash)
            || !workflow::valid_ref(&author)
        {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "Expected an active, valid Artifact within the body limit.",
            ));
        }
        Ok(Some(Self {
            kind,
            title,
            revision,
            hash,
            author,
            source,
            created,
            updated,
        }))
    }
}

pub(in crate::dolt) struct Receipt {
    operation: Operation,
    link: Link,
    result: ResultRow,
}

pub(in crate::dolt) fn check_receipt(
    snapshot: &Snapshot,
    operation: Operation,
    request: &str,
    area: Option<&str>,
    record: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<Receipt, HiveError> {
    if receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result: ResultRow = receipt.decode_result()?;
    let proof: LinkProof = receipt.decode_evidence()?;
    let created = workflow::parse_time(&receipt.created_at).ok_or_else(pending_commit_uncertain)?;
    proof
        .verify(
            operation,
            &snapshot.workspace_id,
            request,
            actor,
            &receipt.fingerprint,
            created,
        )
        .map_err(|_| pending_commit_uncertain())?;
    if receipt.kind != operation.name()
        || receipt.authorization_ref != proof.authorization_ref(|e| &e.authorization_ref)
    {
        return Err(pending_commit_uncertain());
    }
    let link = match proof {
        Proof::Reviewed(evidence) => evidence.link,
        Proof::Routine { scope, .. } => scope.link,
    };
    if result.version != 1
        || area != Some(link.area_id.as_str())
        || result.area_id != link.area_id
        || result.issue_id != link.issue_id
        || record.is_some_and(|id| id != result.artifact_id)
        || link
            .artifact_id
            .as_ref()
            .is_some_and(|id| id != &result.artifact_id)
        || !is_uuid_v7(&result.artifact_id)
        || !is_uuid_v7(&result.artifact_revision)
        || link.expected_artifact_revision.as_ref() == Some(&result.artifact_revision)
        || link.expected_target_revision.is_some() != result.target_revision.is_some()
        || result
            .target_revision
            .as_ref()
            .is_some_and(|r| !is_uuid_v7(r) || Some(r) == link.expected_target_revision.as_ref())
    {
        return Err(pending_commit_uncertain());
    }
    Ok(Receipt {
        operation,
        link,
        result,
    })
}

impl Receipt {
    pub(in crate::dolt) fn check_current_scope(
        &self,
        snapshot: &mut Snapshot,
    ) -> Result<(), HiveError> {
        super::super::Scope {
            kind: self.link.target().0,
            id: self.link.target().1,
        }
        .verify(snapshot)?;
        let head = snapshot.commit.clone();
        let exists: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT id FROM artifacts AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 1"
                )
            },
            (&self.result.artifact_id,),
        )?;
        if exists.is_empty() {
            return Err(workflow::unverified());
        }
        if let Some(index) = self.link.document_index {
            named::check_slot(
                snapshot,
                &head,
                self.link.target().1,
                index,
                Some(&self.result.artifact_id),
            )?;
        }
        verify_direct(
            snapshot,
            &head,
            &self.result.artifact_id,
            Some(self.link.target()),
        )
    }

    pub(in crate::dolt) fn verify(
        self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        let base = &receipt.base_commit;
        let result = &self.result;
        let link = &self.link;
        let id = &result.artifact_id;
        require_active_area_at(&mut snapshot.connection, &link.area_id, base, ARCHIVED)?;
        let existing = self.operation == Operation::UpdateForIssue;
        verify_direct(snapshot, base, id, existing.then(|| link.target()))?;
        verify_direct(snapshot, introduced, id, Some(link.target()))?;

        let name = if let Some(index) = link.document_index {
            let issue = link.target().1;
            named::check_slot(snapshot, base, issue, index, None)?;
            named::check_slot(snapshot, introduced, issue, index, Some(id))?;
            Some(named::name_at(snapshot, base, issue, index)?)
        } else {
            None
        };
        let before = Artifact::read(snapshot, base, id)?;
        let after = Artifact::read(snapshot, introduced, id)?.ok_or_else(workflow::unverified)?;
        let valid = match (&link.expected_artifact_revision, before) {
            (None, None) => {
                after.author == receipt.actor_ref
                    && after.created == receipt.created_at
                    && after.source.is_none()
            }
            (Some(expected), Some(old)) => {
                old.revision == *expected
                    && old.author == after.author
                    && old.created == after.created
                    && old.source == after.source
                    && old.title == after.title
                    && old.kind == after.kind
                    && (!existing || old.hash != after.hash)
            }
            _ => false,
        };
        if !valid
            || after.revision != result.artifact_revision
            || after.updated != receipt.created_at
            || link.fingerprint(
                &snapshot.workspace_id,
                &receipt.actor_ref,
                &after.kind,
                &after.title,
                &after.hash,
                name.as_deref(),
            )? != receipt.fingerprint
        {
            return Err(workflow::unverified());
        }
        let created = u64::from(link.artifact_id.is_none());
        let mut delta = vec![
            ("artifacts", created, 0, 1 - created),
            ("operation_receipts", 1, 0, 0),
        ];
        if let (Some(expected), Some(next)) =
            (&link.expected_target_revision, &result.target_revision)
        {
            if let Some(endpoint) = link.endpoint() {
                let db = &mut snapshot.connection;
                let old = Issue::read(db, &endpoint, Some(base))?;
                old.validate_state(db, &endpoint, Some(base))?;
                let new = Issue::read(db, &endpoint, Some(introduced))?;
                new.verify_revision(&old, next, &old.updated_at)?;
                if old.revision != *expected || new.parent != old.parent {
                    return Err(workflow::unverified());
                }
            } else {
                super::super::create::verify_area_revision(
                    snapshot,
                    base,
                    introduced,
                    &link.area_id,
                    expected,
                    next,
                )?;
            }
            let (table, join, _) = link.target().0.tables();
            delta.extend([(table, 0, 0, 1), (join, 1, 0, 0)]);
            if link.document_index.is_some() {
                delta.push(("task_artifacts", 1, 0, 0));
            }
            delta.sort_unstable();
        } else {
            let owners: Vec<String> = snapshot.exec_rows(
                |_| format!(
                "SELECT area_id FROM issues AS OF '{base}' WHERE CAST(id AS BINARY) = ? LIMIT 2"),
                (&link.issue_id,),
            )?;
            if owners != [link.area_id.as_str()] {
                return Err(workflow::unverified());
            }
        }
        verify_delta(&mut snapshot.connection, base, introduced, &delta)?;
        Ok(VerifiedReceipt {
            scope: json!({"area_id":link.area_id,"issue_id":link.issue_id,"artifact_id":id}),
            result: json!(result),
        })
    }
}
