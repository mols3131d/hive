//! Select transfer targets from historical results before verifying the original
//! receipt bytes, evidence, fingerprints and changes at the introduction commit.

mod legacy_registry;

use super::{Kind, receipt::ScopedReceipt, require_clean};
use crate::dolt::receipt_history::{receipt_at, receipt_introduction};
use crate::dolt::{
    Snapshot, context, directive_receipt, is_uuid_v7, issue,
    project::planning::{self, add_issue},
};
use crate::error::{HiveError, pending_commit_uncertain as uncertain};
use serde_json::Value;

fn transfer_target(kind: Kind, result: Value) -> Result<(Option<String>, String), HiveError> {
    let (area, record) = match kind {
        Kind::AreaCreate => (&result["parent_id"], &result["area_id"]),
        Kind::ProjectAddIssue => return add_issue::transfer_target(result),
        Kind::ProjectCreate | Kind::ProjectSetSlug => return planning::transfer_target(result),
        Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => {
            (&result["area_id"], &result["artifact_id"])
        }
        Kind::SetParent => (&result["issue"]["area_id"], &result["issue"]["issue_id"]),
        Kind::Create
        | Kind::Note
        | Kind::Update
        | Kind::DependencyAdd
        | Kind::DependencyRemove
        | Kind::Transition(_) => (&result["area_id"], &result["issue_id"]),
    };

    let area = match area {
        Value::Null => None,
        Value::String(id) => Some(id.clone()),
        _ => return Err(uncertain()),
    };
    Ok((area, record.as_str().ok_or_else(uncertain)?.to_owned()))
}

/// Check stored decisions at their original commit times. This grants no
/// present-day authorization and requires no current delegation or Claim.
pub(crate) fn verify_transfer_receipts(
    snapshot: &mut Snapshot,
    revision: &str,
    expected: usize,
) -> Result<(), HiveError> {
    if snapshot.commit != revision {
        return Err(uncertain());
    }
    require_clean(&mut snapshot.connection, revision)?;
    let requests: Vec<String> =
        snapshot.records("operation_receipts", "request_id", "request_id")?;
    if requests.len() != expected {
        return Err(uncertain());
    }
    for request in requests {
        let receipt = receipt_at(snapshot, &request, revision, None)?.ok_or_else(uncertain)?;
        let introduced = receipt_introduction(snapshot, &request, &receipt)?;
        if receipt.kind == directive_receipt::KIND {
            context::verify_activation_history(snapshot, &request, &receipt, &introduced)?;
            continue;
        }
        if matches!(receipt.kind.as_str(), "bot.register" | "bot.retire") {
            legacy_registry::verify(snapshot, &request, &receipt, &introduced)?;
            continue;
        }
        let kind: Kind =
            serde_json::from_value(Value::String(receipt.kind.clone())).map_err(|_| uncertain())?;
        let (area, record) = transfer_target(kind, receipt.decode_result()?)?;
        if !is_uuid_v7(&record) || area.as_deref().is_some_and(|id| !is_uuid_v7(id)) {
            return Err(uncertain());
        }
        let scoped = ScopedReceipt::read(
            snapshot,
            kind,
            &request,
            area.as_deref(),
            Some(&record),
            &receipt.actor_ref,
            &receipt,
        )?;
        if let ScopedReceipt::Note(note) = scoped {
            // Historical v1 notes can omit the Claim. Use the operation
            // inspector's original scope and effect checks for these records.
            issue::note::verify_effect(snapshot, &introduced, &receipt, &note, None)?;
        } else {
            scoped.verify(snapshot, &introduced, &receipt)?;
        }
    }
    require_clean(&mut snapshot.connection, revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_membership_routes_by_member_area_and_project() {
        let mut row = json!({
            "version": 1, "project_id": "project", "project_revision": "p2",
            "membership": {"issue_id": "issue", "issue_revision": "i2", "area_id": "area"}
        });
        let (area, record) = transfer_target(Kind::ProjectAddIssue, row.clone()).unwrap();
        assert_eq!(area.as_deref(), Some("area"));
        assert_eq!(record, "project");
        assert!(transfer_target(Kind::ProjectCreate, row.clone()).is_err());
        row["membership"] = json!(["area", "issue", "i2"]);
        assert!(transfer_target(Kind::ProjectAddIssue, row.clone()).is_err());
        row["membership"] = Value::Null;
        assert!(transfer_target(Kind::ProjectAddIssue, row.clone()).is_err());
        assert_eq!(
            transfer_target(Kind::ProjectSetSlug, row).unwrap(),
            (None, "project".into())
        );
    }
}
