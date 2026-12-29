//! Guard and stage Issue transitions, and check historical review dependencies
//! before verifying the stored changes.

mod claim_request;
mod command;
mod evidence;
mod receipt;
mod reconcile;
mod record;
mod rows;
mod state;
mod submission_history;
mod write_review;

use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

pub(super) use command::{Selection, dispatch};
use evidence::{EpicSubmission, Proof, ReviewBinding, Stopped};
pub(in crate::dolt) use receipt::check_scope;
pub(in crate::dolt) use record::Record;
pub(in crate::dolt) use rows::Claim;
use rows::Issue;

use crate::dolt::{
    Snapshot, read_error,
    receipt_history::HistoricalReceipt,
    workflow,
    writes::{self, Kind, Mutation, StagedMutation, VerifiedReceipt, WriteIdentity, invalid},
};
use crate::error::{ErrorCode, HiveError};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
pub(in crate::dolt) enum Operation {
    #[serde(rename = "issue.select")]
    Select,
    #[serde(rename = "issue.claim")]
    Claim,
    #[serde(rename = "issue.release")]
    Release,
    #[serde(rename = "issue.recover")]
    Recover,
    #[serde(rename = "issue.submit")]
    Submit,
    #[serde(rename = "issue.submit-epic")]
    SubmitEpic,
    #[serde(rename = "issue.request-changes")]
    RequestChanges,
    #[serde(rename = "issue.accept")]
    Accept,
    #[serde(rename = "issue.cancel")]
    Cancel,
    #[serde(rename = "issue.reopen")]
    Reopen,
}

impl Operation {
    pub(in crate::dolt) fn parse(kind: &str) -> Option<Self> {
        match kind {
            "issue.select" => Some(Self::Select),
            "issue.claim" => Some(Self::Claim),
            "issue.release" => Some(Self::Release),
            "issue.recover" => Some(Self::Recover),
            "issue.submit" => Some(Self::Submit),
            "issue.submit-epic" => Some(Self::SubmitEpic),
            "issue.request-changes" => Some(Self::RequestChanges),
            "issue.accept" => Some(Self::Accept),
            "issue.cancel" => Some(Self::Cancel),
            "issue.reopen" => Some(Self::Reopen),
            _ => None,
        }
    }

    pub(in crate::dolt) fn name(self) -> &'static str {
        match self {
            Self::Select => "issue.select",
            Self::Claim => "issue.claim",
            Self::Submit => "issue.submit",
            Self::SubmitEpic => "issue.submit-epic",
            Self::RequestChanges => "issue.request-changes",
            Self::Accept => "issue.accept",
            Self::Recover => "issue.recover",
            Self::Release => "issue.release",
            Self::Cancel => "issue.cancel",
            Self::Reopen => "issue.reopen",
        }
    }

    pub(in crate::dolt) fn label(self) -> &'static str {
        match self {
            Self::Select => "Task select",
            Self::Claim => "Task claim",
            Self::Cancel => "Task cancel",
            Self::Reopen => "Task reopen",
            _ => writes::public::operation(self.name()),
        }
    }

    pub(in crate::dolt) fn grants(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Claim => &[
                ("issues", "UPDATE"),
                ("issue_updates", "INSERT"),
                ("issue_claims", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::Release | Self::Recover | Self::Submit => &[
                ("issues", "UPDATE"),
                ("issue_updates", "INSERT"),
                ("issue_claims", "DELETE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::Select
            | Self::SubmitEpic
            | Self::RequestChanges
            | Self::Accept
            | Self::Cancel
            | Self::Reopen => &[
                ("issues", "UPDATE"),
                ("issue_updates", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
        }
    }

    fn body_limit(self) -> usize {
        match self {
            Self::Accept => MAX_RESOLUTION_BYTES,
            Self::Submit | Self::SubmitEpic | Self::RequestChanges => MAX_RESULT_BYTES,
            Self::Cancel | Self::Reopen => reconcile::MAX_REASON_BYTES,
            _ => MAX_REASON_BYTES,
        }
    }

    fn is_reconciliation(self) -> bool {
        matches!(self, Self::Cancel | Self::Reopen)
    }
}

const MAX_REASON_BYTES: usize = 1024;
const MAX_RESULT_BYTES: usize = 256 * 1024;
const MAX_RESOLUTION_BYTES: usize = 65_535;

fn valid_reason(body: &str) -> bool {
    body.len() <= MAX_REASON_BYTES && !body.trim().is_empty() && !body.chars().any(char::is_control)
}

fn valid_result(body: &str) -> bool {
    body.len() <= MAX_RESULT_BYTES && !body.trim().is_empty() && !body.contains('\0')
}

#[derive(Clone, Copy)]
struct Request<'a> {
    operation: Operation,
    workspace: &'a str,
    area: &'a str,
    issue: &'a str,
    actor: &'a str,
    id: &'a str,
    expected: &'a str,
    holder: Option<&'a str>,
    stopped: Option<&'a Stopped>,
    result_evidence_ref: Option<&'a str>,
    epic: Option<&'a EpicSubmission>,
    review: Option<&'a ReviewBinding>,
    reason_sha256: Option<&'a str>,
}

struct Transition<'a> {
    area_source: Option<&'static str>,
    request: Request<'a>,
    fingerprint: String,
    proof: Proof,
    body: String,
}

impl Transition<'_> {
    fn verify_submission_review(
        &self,
        snapshot: &mut Snapshot,
        base: &str,
    ) -> Result<(), HiveError> {
        if let Some(review) = self.proof.review() {
            submission_history::verify(snapshot, base, &self.request, review)?;
        }
        Ok(())
    }
}

impl Mutation for Transition<'_> {
    type Guard = (Issue, Option<Claim>);

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::Transition(self.request.operation),
            request_id: self.request.id,
            area_id: Some(self.request.area),
            record_id: Some(self.request.issue),
            actor: self.request.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(),
        }
    }

    fn routine(&self) -> Option<&writes::Routine> {
        match &self.proof {
            Proof::Reviewed(_) => None,
            Proof::Routine(evidence) => Some(&evidence.routine),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        self.request.verify(&self.proof, &self.fingerprint, now)
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.proof, self.identity().kind)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let owners: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT i.area_id FROM issues AS OF '{commit}' i JOIN areas AS OF '{commit}' a
                 ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
                 WHERE CAST(i.id AS BINARY) = ? LIMIT 2"
                )
            },
            (self.request.issue,),
        )?;
        match (owners.as_slice(), self.area_source) {
            ([owner], _) if owner == self.request.area => Ok(()),
            ([_], Some(source)) => Err(invalid(
                "The selected Area must match the Task's owning Area.",
            )
            .with_input("area", source)),
            _ => Err(workflow::unverified()),
        }
    }

    fn verify_replay_decision(&self, snapshot: &mut Snapshot, base: &str) -> Result<(), HiveError> {
        self.verify_submission_review(snapshot, base)
    }

    fn guard(
        &self,
        db: &mut Transaction<'_>,
        snapshot: &mut Snapshot,
    ) -> Result<Self::Guard, HiveError> {
        let request = &self.request;
        let issue = Issue::read(db, request.issue, None)?;
        request.check_issue(&issue)?;
        let claim = if request.stopped.is_some() {
            Claim::read(db, request.issue, None)?
        } else {
            None
        };
        request.check_readiness(db, &issue, None)?;
        let base = snapshot.commit.clone();
        self.verify_submission_review(snapshot, &base)?;
        if request.operation.is_reconciliation() {
            reconcile::check_closure(db, request, None)?;
            reconcile::check_graph(
                &mut crate::dolt::records::RecordReader::Online(snapshot),
                request,
            )?;
        }
        Ok((issue, claim))
    }

    fn stage(
        &self,
        db: &mut Transaction<'_>,
        (before, claim): Self::Guard,
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError> {
        let request = &self.request;
        let record = self.record(&before.status, claim.as_ref(), now)?;
        record.require_new_ids(db, None)?;
        if request.operation.is_reconciliation() {
            reconcile::stage_issue(db, request, &record, sql_time, &self.body)?;
        } else {
            let closure = (request.operation == Operation::Accept).then_some((
                sql_time,
                request.actor,
                self.body.as_str(),
            ));
            db.exec_drop(
                "UPDATE issues SET status = ?, revision = ?, updated_at = ?,
                closed_at = ?, closed_by_ref = ?, resolution_note = ?
             WHERE CAST(id AS BINARY) = ? AND CAST(area_id AS BINARY) = ?
               AND CAST(revision AS BINARY) = ? AND CAST(status AS BINARY) = ?",
                (
                    record.status.as_str(),
                    &record.issue_revision,
                    sql_time,
                    closure.map(|(time, _, _)| time),
                    closure.map(|(_, actor, _)| actor),
                    closure.map(|(_, _, body)| body),
                    request.issue,
                    request.area,
                    request.expected,
                    &record.previous_status,
                ),
            )
            .map_err(read_error)?;
        }
        if db.affected_rows() != 1 {
            return Err(stale());
        }
        if let Some((claim, holder)) = record.effect.claim() {
            db.exec_drop(
                "INSERT INTO issue_claims (issue_id, claim_id, holder_ref, acquired_at)
                 VALUES (?, ?, ?, ?)",
                (request.issue, claim, holder, sql_time),
            )
            .map_err(read_error)?;
        }
        if let Some(stopped) = record.effect.stopped() {
            db.exec_drop(
                "DELETE FROM issue_claims WHERE CAST(issue_id AS BINARY) = ?
                 AND CAST(claim_id AS BINARY) = ? AND CAST(holder_ref AS BINARY) = ?",
                (
                    request.issue,
                    &stopped.stop.claim_id,
                    &stopped.stop.holder_ref,
                ),
            )
            .map_err(read_error)?;
            if db.affected_rows() != 1 {
                return Err(claim_mismatch());
            }
        }
        let kind = self.identity().kind;
        let encoded = writes::encode(&record, kind)?;
        db.exec_drop(
            "INSERT INTO issue_updates (id, issue_id, kind, body, author_ref, created_at, transition_json)
             VALUES (?, ?, 'transition', ?, ?, ?, ?)",
            (&record.transition_id, request.issue, &self.body, request.actor, sql_time, &encoded),
        ).map_err(read_error)?;
        Ok(StagedMutation {
            record_id: record.issue_id,
            result: encoded,
        })
    }
}

impl Record {
    pub(in crate::dolt) fn verify_write_effect(
        &self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        let result = verify_effect(snapshot, introduced, receipt, self)?;
        Ok(VerifiedReceipt {
            result,
            scope: json!({"area_id": self.area_id, "issue_id": self.issue_id}),
        })
    }
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    record: &Record,
) -> Result<Value, HiveError> {
    let binding = record.request(&snapshot.workspace_id);
    if binding.review.is_some() {
        let evidence = Proof::decode(record.version, receipt)?;
        let review = evidence.review().ok_or_else(workflow::unverified)?;
        let workspace = snapshot.workspace_id.clone();
        let binding = record.request(&workspace);
        submission_history::verify(snapshot, &receipt.base_commit, &binding, review)?;
    }
    receipt::verify_rows(snapshot, introduced, receipt, record)
}

fn claim_mismatch() -> HiveError {
    HiveError::new(
        ErrorCode::ClaimConflict,
        "The exact current Claim and holder do not match. Check task show and verify the original holder with operation show before acting on a stop.",
    )
}

fn invalid_record(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::InvalidRecord, message)
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The expected Task revision is stale.",
    )
}
