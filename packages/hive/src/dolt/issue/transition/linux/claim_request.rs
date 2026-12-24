//! Locate the current Claim's own request for the recorded actor. The locator
//! is not confirmation. Only operation show verifies history and returns a holder.

use super::{Claim, Operation, Record, Snapshot, check_scope, workflow};
use crate::dolt::receipt_history::receipt_at;
use crate::error::HiveError;

impl Claim {
    pub(in crate::dolt) fn request_id(
        snapshot: &mut Snapshot,
        area: &str,
        issue: &str,
        actor: &str,
    ) -> Result<Option<String>, HiveError> {
        let claim = Self::read(&mut snapshot.connection, issue, Some(&snapshot.commit))?
            .ok_or_else(workflow::unverified)?;
        // The writer stamps both rows at acquisition. Use the timestamp only
        // to bound the lookup, then compare the exact typed effect and receipt.
        let rows: Vec<(String, Option<String>)> = snapshot.exec_rows(
            |commit| format!(
                "SELECT u.id, CASE WHEN OCTET_LENGTH(u.transition_json) <= ? THEN u.transition_json END
                 FROM issue_updates AS OF '{commit}' AS u
                 JOIN issue_claims AS OF '{commit}' AS c ON c.issue_id = u.issue_id
                   AND CAST(c.issue_id AS BINARY) = CAST(u.issue_id AS BINARY)
                   AND c.acquired_at = u.created_at
                 WHERE u.issue_id = ? AND CAST(u.issue_id AS BINARY) = ?
                   AND CAST(u.kind AS BINARY) = 'transition'
                   AND CAST(u.author_ref AS BINARY) = ? LIMIT 2"
            ),
            (workflow::MAX_DECLARATION_BYTES, issue, issue, actor),
        )?;
        if rows.is_empty() {
            return Ok(None);
        }
        let [(id, Some(typed))] = rows.as_slice() else {
            return Err(workflow::unverified());
        };
        let record: Record = serde_json::from_str(typed).map_err(|_| workflow::unverified())?;
        if record.transition_id != *id
            || record.effect.claim() != Some((&claim.id, &claim.holder))
            || record.actor_ref != actor
            || record.issue_id != issue
            || record.area_id != area
        {
            return Err(workflow::unverified());
        }
        let request = record.request_id;
        let receipt = receipt_at(snapshot, &request, &snapshot.commit.clone(), None)?
            .filter(|receipt| receipt.result == *typed && receipt.created_at == claim.acquired_at)
            .ok_or_else(workflow::unverified)?;
        check_scope(
            snapshot,
            Operation::Claim,
            &request,
            area,
            issue,
            actor,
            &receipt,
        )?;
        Ok(Some(request))
    }
}
