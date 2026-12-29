//! Validate a historical transition's scope, evidence and exact database delta.

use mysql::prelude::Queryable;
use serde_json::{Value, json};

use super::{
    Claim, Operation, Record, Request,
    evidence::{EvidenceRefs, Proof},
    reconcile,
    rows::{Issue, as_of},
    valid_reason, valid_result,
};
use crate::dolt::{
    Snapshot, read_error,
    receipt_history::{HistoricalReceipt, verify_delta},
    workflow,
    writes::{self, Kind, digest, valid_revision},
};
use crate::error::HiveError;

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    operation: Operation,
    request: &str,
    area: &str,
    issue: &str,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<Record, HiveError> {
    let record: Record =
        serde_json::from_str(&receipt.result).map_err(|_| workflow::unverified())?;
    let evidence = Proof::decode(record.version, receipt)?;
    if receipt.kind != operation.name()
        || receipt.actor_ref != actor
        || record.effect.operation() != operation
        || record.request_id != request
        || record.area_id != area
        || record.issue_id != issue
        || record.actor_ref != actor
        || operation.next_status(&record.previous_status) != Some(record.status.as_str())
        || !record.valid_ids()
        || !valid_revision(&record.previous_issue_revision)
        || evidence.authorization_ref() != receipt.authorization_ref
        || record.version != evidence.version()
        || record.evidence != evidence.references()
    {
        return Err(workflow::unverified());
    }
    let binding = record.request(&snapshot.workspace_id);
    let routine_review = match &record.evidence {
        EvidenceRefs::Routine {
            approval_ref,
            reviewed_at,
            ..
        } => approval_ref.as_deref().zip(reviewed_at.as_deref()),
        EvidenceRefs::Reviewed { .. } => None,
    };
    if binding.fingerprint(routine_review) != receipt.fingerprint {
        return Err(workflow::unverified());
    }
    let created = workflow::parse_time(&receipt.created_at).ok_or_else(workflow::unverified)?;
    binding.verify(&evidence, &receipt.fingerprint, created)?;
    if (operation.is_reconciliation() || record.version != 1)
        && (writes::encode(&record, Kind::Transition(operation))? != receipt.result
            || writes::encode(&evidence, Kind::Transition(operation))? != receipt.workflow_evidence)
    {
        return Err(workflow::unverified());
    }
    Ok(record)
}

pub(super) fn verify_rows(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    record: &Record,
) -> Result<Value, HiveError> {
    let base = &receipt.base_commit;
    let db = &mut snapshot.connection;
    let binding = record.request(&snapshot.workspace_id);
    let before = Issue::read(db, binding.issue, Some(base))?;
    let after = Issue::read(db, binding.issue, Some(introduced))?;
    binding.check_issue(&before)?;
    binding.check_readiness(db, &before, Some(base))?;
    if before.status != record.previous_status {
        return Err(workflow::unverified());
    }
    if binding.operation.is_reconciliation() {
        reconcile::verify_issue(db, &binding, introduced, receipt)?;
    }
    record.require_new_ids(db, Some(base))?;

    if binding.stopped.is_some() {
        let claim = Claim::read(db, binding.issue, Some(base))?;
        let created = workflow::parse_time(&receipt.created_at).ok_or_else(workflow::unverified)?;
        binding.check_stop(claim.as_ref(), created)?;
    }

    if after.area != before.area
        || after.kind != before.kind
        || after.status != record.status
        || after.revision != record.issue_revision
        || after.updated_at != receipt.created_at
        || after.unchanged_fields != before.unchanged_fields
        || after.claimed != record.effect.claim().is_some()
    {
        return Err(workflow::unverified());
    }

    let expected_closure = if binding.operation == Operation::Accept {
        let review = binding.review.ok_or_else(workflow::unverified)?;
        (
            Some(receipt.created_at.as_str()),
            Some(record.actor_ref.as_str()),
            Some(review.body_sha256.as_str()),
        )
    } else {
        (None, None, None)
    };
    if !binding.operation.is_reconciliation()
        && (
            after.closed_at.as_deref(),
            after.closed_by.as_deref(),
            after.resolution_digest.as_deref(),
        ) != expected_closure
    {
        return Err(workflow::unverified());
    }

    verify_update(db, introduced, receipt, record, &binding)?;

    let mut expected = vec![
        ("issue_updates", 1, 0, 0),
        ("issues", 0, 0, 1),
        ("operation_receipts", 1, 0, 0),
    ];
    if let Some((id, holder)) = record.effect.claim() {
        let claim = Claim::read(db, &record.issue_id, Some(introduced))?;
        if !matches!(claim, Some(claim)
            if claim.id == id && claim.holder == holder && claim.acquired_at == receipt.created_at)
        {
            return Err(workflow::unverified());
        }
        expected.insert(0, ("issue_claims", 1, 0, 0));
    } else if binding.stopped.is_some() {
        expected.insert(0, ("issue_claims", 0, 1, 0));
    }
    verify_delta(db, base, introduced, &expected)?;
    Ok(result(record, &binding))
}

fn verify_update(
    db: &mut impl Queryable,
    introduced: &str,
    receipt: &HistoricalReceipt,
    record: &Record,
    binding: &Request<'_>,
) -> Result<(), HiveError> {
    let at = as_of(Some(introduced))?;
    type UpdateRow = (
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
    );
    let update: Option<UpdateRow> = db.exec_first(
        format!("SELECT issue_id, kind, CASE WHEN OCTET_LENGTH(body) <= ? THEN body END, author_ref, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ'),
                 CASE WHEN OCTET_LENGTH(transition_json) <= ? THEN transition_json END
                 FROM issue_updates{at} WHERE CAST(id AS BINARY) = ?"),
        (binding.operation.body_limit(),
         workflow::MAX_DECLARATION_BYTES, &record.transition_id),
    ).map_err(read_error)?;
    let Some((issue, kind, Some(body), actor, created, Some(typed))) = update else {
        return Err(workflow::unverified());
    };
    if issue != record.issue_id
        || kind != "transition"
        || actor != record.actor_ref
        || created != receipt.created_at
        || typed != receipt.result
        || !body_matches(binding, &body)
    {
        return Err(workflow::unverified());
    }
    Ok(())
}

fn body_matches(binding: &Request<'_>, body: &str) -> bool {
    if let Some(stopped) = binding.stopped {
        return digest(body.as_bytes()) == stopped.body_sha256
            && if binding.operation == Operation::Submit {
                valid_result(body)
            } else {
                valid_reason(body)
            };
    }
    let expected = binding
        .epic
        .map(|epic| epic.body_sha256.as_str())
        .or_else(|| binding.review.map(|review| review.body_sha256.as_str()));
    if let Some(expected) = expected {
        return valid_result(body) && digest(body.as_bytes()) == expected;
    }
    match binding.reason_sha256 {
        Some(expected) => reconcile::reason_digest(body).is_ok_and(|digest| digest == expected),
        None => body.is_empty(),
    }
}

fn result(record: &Record, binding: &Request<'_>) -> Value {
    let mut result = json!({
        "version": record.version, "area_id": record.area_id, "issue_id": record.issue_id,
        "issue_revision": record.issue_revision, "status": record.status, "transition_id": record.transition_id,
    });
    if let Some((claim, holder)) = record.effect.claim() {
        result["claim_id"] = json!(claim);
        result["holder_ref"] = json!(holder);
    }
    if let Some(stopped) = binding.stopped {
        result["former_claim_id"] = json!(stopped.stop.claim_id);
        result["former_holder_ref"] = json!(stopped.stop.holder_ref);
        result["stop_evidence_ref"] = json!(stopped.stop.evidence_ref);
        result["request_id"] = json!(record.request_id);
        result["previous_status"] = json!(record.previous_status);
        result["previous_issue_revision"] = json!(record.previous_issue_revision);
        if let Some(reference) = binding.result_evidence_ref {
            result["result_evidence_ref"] = json!(reference);
            result["result_sha256"] = json!(stopped.body_sha256);
        }
    }
    if let Some(epic) = binding.epic {
        result["result_evidence_ref"] = json!(epic.result_evidence_ref);
        result["result_sha256"] = json!(epic.body_sha256);
    }
    if let Some(review) = binding.review {
        result["submission_id"] = json!(review.submission_id);
        result["cancelled_child_ids"] = json!(review.cancelled_child_ids);
    }
    result
}
