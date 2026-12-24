//! Version 1 payload for the Issue-note receipt. The writer must bind the
//! normalized request (including the note bytes) to the fingerprint and insert
//! the note, advance the Issue revision and publish this receipt atomically.
//! Historical workflow evidence records the declaration at that boundary.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    HOLDER_NOTE_KINDS,
    fingerprint::{KIND, MAX_BODY_BYTES, NoteFingerprint},
};
use crate::dolt::{
    Snapshot, context_workflow as workflow, is_uuid_v7,
    receipt_history::{HistoricalReceipt, valid_sha256},
    writes::{Kind, Proof, VerifiedReceipt, valid_revision},
};
use crate::error::{HiveError, pending_commit_uncertain};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct NoteResult {
    pub(super) version: u8,
    pub(super) area_id: String,
    pub(super) issue_id: String,
    pub(super) note_id: String,
    pub(super) issue_revision: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoteEvidence {
    pub(super) version: u8,
    pub(super) operation: String,
    pub(super) workspace_id: String,
    pub(super) request_id: String,
    pub(super) fingerprint: String,
    pub(super) actor_ref: String,
    pub(super) bot_id: Option<String>,
    pub(super) area_id: String,
    pub(super) issue_id: String,
    pub(super) expected_issue_revision: String,
    pub(super) claim_id: Option<String>,
    pub(super) authorization_ref: String,
    pub(super) evidence_id: String,
    pub(super) revision: String,
    pub(super) source_ref: String,
    pub(super) issuer_ref: String,
    pub(super) valid_from: String,
    pub(super) expires_at: String,
    pub(super) withdrawn: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NoteScope {
    pub(super) area_id: String,
    pub(super) issue_id: String,
    pub(super) expected_issue_revision: String,
    pub(super) claim_id: String,
}

pub(super) type NoteProof = Proof<NoteEvidence, NoteScope>;

pub(in crate::dolt) struct ScopedNote {
    pub(in crate::dolt) result: NoteResult,
    claim_id: Option<String>,
    expected_issue_revision: String,
    has_bot: bool,
}

impl ScopedNote {
    pub(in crate::dolt) fn verify_write_effect(
        &self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        if self.claim_id.is_none() || self.has_bot {
            return Err(pending_commit_uncertain());
        }
        verify_effect(snapshot, introduced, receipt, self, Some(HOLDER_NOTE_KINDS))?;
        Ok(VerifiedReceipt {
            result: json!(self.result),
            scope: json!({"area_id": self.result.area_id, "issue_id": self.result.issue_id}),
        })
    }
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    area: &str,
    issue: &str,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedNote, HiveError> {
    if receipt.kind != KIND || receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result: NoteResult =
        serde_json::from_str(&receipt.result).map_err(|_| workflow::unverified())?;
    let proof: NoteProof =
        serde_json::from_str(&receipt.workflow_evidence).map_err(|_| workflow::unverified())?;
    if result.version != 1
        || result.area_id != area
        || result.issue_id != issue
        || !is_uuid_v7(&result.note_id)
        || !workflow::valid_ref(&result.issue_revision)
    {
        return Err(workflow::unverified());
    }
    let evidence = match proof {
        Proof::Routine { routine, scope } => {
            if !routine.verifies(
                Kind::Note,
                &snapshot.workspace_id,
                actor,
                request,
                &receipt.fingerprint,
            ) || routine.authorization_ref() != receipt.authorization_ref
                || scope.area_id != area
                || scope.issue_id != issue
                || !is_uuid_v7(&scope.claim_id)
                || !valid_revision(&scope.expected_issue_revision)
                || scope.expected_issue_revision == result.issue_revision
                || workflow::parse_time(&receipt.created_at).is_none()
            {
                return Err(workflow::unverified());
            }
            return Ok(ScopedNote {
                result,
                claim_id: Some(scope.claim_id),
                expected_issue_revision: scope.expected_issue_revision,
                has_bot: false,
            });
        }
        Proof::Reviewed(e) => e,
    };
    if evidence.version != 1
        || evidence.operation != KIND
        || evidence.workspace_id != snapshot.workspace_id
        || evidence.request_id != request
        || evidence.fingerprint != receipt.fingerprint
        || evidence.actor_ref != actor
        || evidence.area_id != area
        || evidence.issue_id != issue
        || evidence.authorization_ref != receipt.authorization_ref
        || evidence.bot_id.as_deref().is_some_and(|id| !is_uuid_v7(id))
        || evidence
            .claim_id
            .as_deref()
            .is_some_and(|id| !is_uuid_v7(id))
        || ![
            &evidence.evidence_id,
            &evidence.revision,
            &evidence.source_ref,
            &evidence.issuer_ref,
            &evidence.authorization_ref,
            &evidence.expected_issue_revision,
        ]
        .into_iter()
        .all(|value| workflow::valid_ref(value))
        || evidence.expected_issue_revision == result.issue_revision
        || evidence.withdrawn
        || !matches!(
            (workflow::parse_time(&evidence.valid_from),
             workflow::parse_time(&receipt.created_at),
             workflow::parse_time(&evidence.expires_at)),
            (Some(start), Some(created), Some(end)) if start <= created && created < end
        )
    {
        return Err(workflow::unverified());
    }
    Ok(ScopedNote {
        result,
        claim_id: evidence.claim_id,
        expected_issue_revision: evidence.expected_issue_revision,
        has_bot: evidence.bot_id.is_some(),
    })
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    note: &ScopedNote,
    allowed_kinds: Option<&[&str]>,
) -> Result<(), HiveError> {
    let result = &note.result;
    // Both literals have been validated by receipt_introduction.
    let read_issue = |snapshot: &mut Snapshot, commit: &str| {
        snapshot.exec_rows::<(String, String), _>(
            |_| format!("SELECT area_id, revision FROM issues AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"),
            (&result.issue_id,),
        )
    };
    let before = read_issue(snapshot, &receipt.base_commit)?;
    let after = read_issue(snapshot, introduced)?;
    let base_notes: Vec<String> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT id FROM issue_updates AS OF '{}' WHERE CAST(id AS BINARY) = ? LIMIT 2",
                receipt.base_commit
            )
        },
        (&result.note_id,),
    )?;
    type NoteRow = (String, String, String, bool, Option<String>);
    let notes: Vec<NoteRow> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT issue_id, kind, author_ref, transition_json IS NULL,
                     CASE WHEN OCTET_LENGTH(body) <= ? THEN LOWER(SHA2(CAST(body AS BINARY), 256)) END
                     FROM issue_updates AS OF '{introduced}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
            )
        },
        (MAX_BODY_BYTES, &result.note_id),
    )?;
    let [(issue, kind, author, true, Some(body_sha256))] = notes.as_slice() else {
        return Err(workflow::unverified());
    };
    if !matches!(before.as_slice(), [(area, revision)]
        if area == &result.area_id && revision == &note.expected_issue_revision)
        || !matches!(after.as_slice(), [(area, revision)]
            if area == &result.area_id && revision == &result.issue_revision)
        || !base_notes.is_empty()
        || issue != &result.issue_id
        || author != &receipt.actor_ref
        || !matches!(
            kind.as_str(),
            "progress" | "review" | "handoff" | "evidence" | "comment"
        )
        || allowed_kinds.is_some_and(|allowed| !allowed.contains(&kind.as_str()))
        || !valid_sha256(body_sha256)
    {
        return Err(workflow::unverified());
    }
    let fingerprint = NoteFingerprint {
        workspace_id: &snapshot.workspace_id,
        area_id: &result.area_id,
        issue_id: issue,
        actor_ref: author,
        claim_id: note.claim_id.as_deref(),
        expected_issue_revision: &note.expected_issue_revision,
        note_kind: kind,
    };
    if fingerprint.with_body_digest(body_sha256) != receipt.fingerprint {
        return Err(workflow::unverified());
    }
    if let Some(claim) = &note.claim_id {
        let holders: Vec<String> = snapshot.exec_rows(
            |_| format!("SELECT holder_ref FROM issue_claims AS OF '{}'
                         WHERE CAST(issue_id AS BINARY) = ? AND CAST(claim_id AS BINARY) = ? LIMIT 2", receipt.base_commit),
            (&result.issue_id, claim),
        )?;
        if !matches!(holders.as_slice(), [holder] if holder == &receipt.actor_ref) {
            return Err(workflow::unverified());
        }
    }
    Ok(())
}
