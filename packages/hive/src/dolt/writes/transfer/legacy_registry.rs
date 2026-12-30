//! Historical registry changes are verified only during a workspace transfer.
//! Never expose these as operations, return profiles or grant runtime access.

use serde::Deserialize;
use serde_json::json;

use crate::cli::is_slug;
use crate::config_git::is_full_lowercase_oid;
use crate::dolt::{
    Snapshot, is_commit_hash, is_uuid_v7,
    receipt_history::{HistoricalReceipt, verify_delta},
    workflow,
    writes::{digest, valid_title},
};
use crate::error::HiveError;

type Row = (String, String, String, String, Option<String>);
const COLUMNS: &str =
    "id, slug, display_name, revision, DATE_FORMAT(retired_at, '%Y-%m-%dT%H:%i:%s.%fZ')";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    asset_revision: String,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterResult {
    version: u8,
    bot_id: String,
    bot_revision: String,
    asset_revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutionReconciliation {
    bot_id: String,
    db_commit: String,
    reconciled: bool,
    source_ref: String,
    observed_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetireEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    expected_bot_revision: String,
    execution: ExecutionReconciliation,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    reviewer_ref: String,
    reviewed_at: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetireResult {
    version: u8,
    bot_id: String,
    bot_revision: String,
}

fn row_at(snapshot: &mut Snapshot, commit: &str, id: &str) -> Result<Row, HiveError> {
    // The two commit IDs come from the verified receipt introduction edge.
    let rows: Vec<Row> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT {COLUMNS} FROM bots AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
            )
        },
        (id,),
    )?;
    let [row]: [Row; 1] = rows.try_into().map_err(|_| workflow::unverified())?;
    if row.0 != id || !is_uuid_v7(id) || !is_slug(&row.1) || !is_uuid_v7(&row.3) {
        return Err(workflow::unverified());
    }
    Ok(row)
}

pub(super) fn verify(
    snapshot: &mut Snapshot,
    request: &str,
    receipt: &HistoricalReceipt,
    introduced: &str,
) -> Result<(), HiveError> {
    let delta = match receipt.kind.as_str() {
        "bot.register" => {
            registration(snapshot, request, receipt, introduced)?;
            ("bots", 1, 0, 0)
        }
        "bot.retire" => {
            retirement(snapshot, request, receipt, introduced)?;
            ("bots", 0, 0, 1)
        }
        _ => return Err(workflow::unverified()),
    };
    verify_delta(
        &mut snapshot.connection,
        &receipt.base_commit,
        introduced,
        &[delta, ("operation_receipts", 1, 0, 0)],
    )
}

fn registration(
    snapshot: &mut Snapshot,
    request: &str,
    receipt: &HistoricalReceipt,
    introduced: &str,
) -> Result<(), HiveError> {
    let result: RegisterResult = receipt.decode_result()?;
    let proof: RegisterEvidence = receipt.decode_evidence()?;
    let (id, slug, name, revision, retired) = row_at(snapshot, introduced, &result.bot_id)?;
    let fingerprint = json!([
        1,
        receipt.kind,
        snapshot.workspace_id,
        receipt.actor_ref,
        slug,
        name,
        result.asset_revision
    ]);
    let created = workflow::parse_time(&receipt.created_at).ok_or_else(workflow::unverified)?;
    if result.version != 1
        || result.bot_revision != revision
        || retired.is_some()
        || result.asset_revision != proof.asset_revision
        || !is_full_lowercase_oid(&proof.asset_revision)
        || slug.len() > 100
        || !valid_title(&name)
        || digest(fingerprint.to_string().as_bytes()) != receipt.fingerprint
        || proof.version != 1
        || proof.withdrawn
        || proof.workspace_id != snapshot.workspace_id
        || proof.request_id != request
        || proof.actor_ref != receipt.actor_ref
        || proof.operation != receipt.kind
        || proof.fingerprint != receipt.fingerprint
        || proof.authorization_ref != receipt.authorization_ref
        || ![
            &proof.authorization_ref,
            &proof.evidence_id,
            &proof.revision,
            &proof.source_ref,
            &proof.issuer_ref,
        ]
        .into_iter()
        .all(|v| workflow::valid_ref(v))
        || !matches!(
            (workflow::parse_time(&proof.valid_from), workflow::parse_time(&proof.expires_at)),
            (Some(start), Some(end)) if start <= created && created < end
        )
    {
        return Err(workflow::unverified());
    }
    let base = &receipt.base_commit;
    let prior: Vec<String> = snapshot.exec_rows(
        |_| format!("SELECT id FROM bots AS OF '{base}' WHERE id = ? OR slug = ? LIMIT 1"),
        (id, slug),
    )?;
    if !prior.is_empty() {
        return Err(workflow::unverified());
    }
    Ok(())
}

fn retirement(
    snapshot: &mut Snapshot,
    request: &str,
    receipt: &HistoricalReceipt,
    introduced: &str,
) -> Result<(), HiveError> {
    let result: RetireResult = receipt.decode_result()?;
    let proof: RetireEvidence = receipt.decode_evidence()?;
    let base = &receipt.base_commit;
    let (id, slug, name, prior, retired) = row_at(snapshot, base, &result.bot_id)?;
    let stop = &proof.execution;
    let fingerprint = json!([
        1,
        receipt.kind,
        snapshot.workspace_id,
        receipt.actor_ref,
        id,
        prior,
        base,
        stop.reconciled,
        stop.source_ref,
        stop.observed_at
    ]);
    let created = workflow::parse_time(&receipt.created_at).ok_or_else(workflow::unverified)?;
    if result.version != 1
        || prior != proof.expected_bot_revision
        || prior == result.bot_revision
        || retired.is_some()
        || stop.bot_id != id
        || stop.db_commit != *base
        || !stop.reconciled
        || !is_commit_hash(base)
        || proof.version != 1
        || proof.withdrawn
        || proof.workspace_id != snapshot.workspace_id
        || proof.request_id != request
        || proof.actor_ref != receipt.actor_ref
        || proof.operation != receipt.kind
        || proof.fingerprint != receipt.fingerprint
        || proof.authorization_ref != receipt.authorization_ref
        || ![
            &proof.authorization_ref,
            &proof.evidence_id,
            &proof.revision,
            &proof.source_ref,
            &proof.issuer_ref,
            &proof.reviewer_ref,
            &stop.source_ref,
        ]
        .into_iter()
        .all(|v| workflow::valid_ref(v))
        || !matches!(
            (
                workflow::parse_time(&proof.valid_from),
                workflow::parse_time(&stop.observed_at),
                workflow::parse_time(&proof.reviewed_at),
                workflow::parse_time(&proof.expires_at),
            ),
            (Some(start), Some(observed), Some(reviewed), Some(end))
                if start <= observed && observed <= reviewed && reviewed <= created && created < end
        )
        || digest(fingerprint.to_string().as_bytes()) != receipt.fingerprint
        || row_at(snapshot, introduced, &id)?
            != (
                id,
                slug,
                name,
                result.bot_revision,
                Some(receipt.created_at.clone()),
            )
    {
        return Err(workflow::unverified());
    }
    let claims: Vec<bool> = snapshot.exec_rows(
        |_| format!("SELECT EXISTS(SELECT 1 FROM issue_claims AS OF '{base}')"),
        (),
    )?;
    if claims != [false] {
        return Err(workflow::unverified());
    }
    Ok(())
}
