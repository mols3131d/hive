//! Typed transition updates. Build the effect before staging and recover the
//! same request binding when validating the stored record.

use mysql::prelude::Queryable;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{
    Claim, Operation, Request, Transition,
    evidence::{EpicSubmission, EvidenceRefs, ReviewBinding, Stopped},
    invalid_record,
    rows::as_of,
};
use crate::dolt::{is_uuid_v7, read_error, workflow, writes::new_uuid_v7};
use crate::error::HiveError;

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", deny_unknown_fields)]
pub(super) enum Effect {
    #[serde(rename = "issue.select")]
    Select {},
    #[serde(rename = "issue.claim")]
    Claim {
        claim_id: String,
        holder_ref: String,
    },
    #[serde(rename = "issue.release")]
    Release { stopped: Stopped },
    #[serde(rename = "issue.recover")]
    Recover { stopped: Stopped },
    #[serde(rename = "issue.submit")]
    Submit {
        stopped: Stopped,
        result_evidence_ref: String,
    },
    #[serde(rename = "issue.submit-epic")]
    SubmitEpic { submission: EpicSubmission },
    #[serde(rename = "issue.request-changes")]
    RequestChanges { review: ReviewBinding },
    #[serde(rename = "issue.accept")]
    Accept { review: ReviewBinding },
    #[serde(rename = "issue.cancel")]
    Cancel { reason_sha256: String },
    #[serde(rename = "issue.reopen")]
    Reopen { reason_sha256: String },
}

impl Effect {
    pub(super) fn operation(&self) -> Operation {
        match self {
            Self::Select {} => Operation::Select,
            Self::Claim { .. } => Operation::Claim,
            Self::Release { .. } => Operation::Release,
            Self::Recover { .. } => Operation::Recover,
            Self::Submit { .. } => Operation::Submit,
            Self::SubmitEpic { .. } => Operation::SubmitEpic,
            Self::RequestChanges { .. } => Operation::RequestChanges,
            Self::Accept { .. } => Operation::Accept,
            Self::Cancel { .. } => Operation::Cancel,
            Self::Reopen { .. } => Operation::Reopen,
        }
    }

    pub(super) fn claim(&self) -> Option<(&str, &str)> {
        match self {
            Self::Claim {
                claim_id,
                holder_ref,
            } => Some((claim_id, holder_ref)),
            _ => None,
        }
    }

    pub(super) fn stopped(&self) -> Option<&Stopped> {
        match self {
            Self::Release { stopped }
            | Self::Recover { stopped }
            | Self::Submit { stopped, .. } => Some(stopped),
            _ => None,
        }
    }

    fn result_evidence_ref(&self) -> Option<&str> {
        match self {
            Self::Submit {
                result_evidence_ref,
                ..
            } => Some(result_evidence_ref),
            _ => None,
        }
    }

    fn reason_sha256(&self) -> Option<&str> {
        match self {
            Self::Cancel { reason_sha256 } | Self::Reopen { reason_sha256 } => Some(reason_sha256),
            _ => None,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Record {
    pub(super) version: u8,
    pub(super) transition_id: String,
    pub(super) request_id: String,
    pub(super) area_id: String,
    pub(super) issue_id: String,
    pub(super) previous_issue_revision: String,
    pub(super) issue_revision: String,
    pub(super) previous_status: String,
    pub(super) status: String,
    pub(super) actor_ref: String,
    pub(super) evidence: EvidenceRefs,
    pub(super) effect: Effect,
}

impl Transition<'_> {
    pub(super) fn record(
        &self,
        previous_status: &str,
        claim: Option<&Claim>,
        now: OffsetDateTime,
    ) -> Result<Record, HiveError> {
        let request = &self.request;
        let status = request
            .operation
            .next_status(previous_status)
            .ok_or_else(workflow::unverified)?;
        let effect = if let Some(stopped) = request.stopped {
            request.check_stop(claim, now)?;
            let stopped = stopped.clone();
            match request.operation {
                Operation::Release => Effect::Release { stopped },
                Operation::Recover => Effect::Recover { stopped },
                Operation::Submit => Effect::Submit {
                    stopped,
                    result_evidence_ref: request
                        .result_evidence_ref
                        .ok_or_else(workflow::unverified)?
                        .to_owned(),
                },
                _ => return Err(workflow::unverified()),
            }
        } else if let Some(epic) = request.epic {
            Effect::SubmitEpic {
                submission: epic.clone(),
            }
        } else if let Some(review) = request.review {
            match request.operation {
                Operation::RequestChanges => Effect::RequestChanges {
                    review: review.clone(),
                },
                Operation::Accept => Effect::Accept {
                    review: review.clone(),
                },
                _ => return Err(workflow::unverified()),
            }
        } else if request.operation.is_reconciliation() {
            reconciliation_effect(request)?
        } else if let Some(holder) = request.holder {
            Effect::Claim {
                claim_id: new_uuid_v7(now)?,
                holder_ref: holder.to_owned(),
            }
        } else {
            Effect::Select {}
        };
        Ok(Record {
            version: self.proof.version(),
            transition_id: new_uuid_v7(now)?,
            request_id: request.id.to_owned(),
            area_id: request.area.to_owned(),
            issue_id: request.issue.to_owned(),
            previous_issue_revision: request.expected.to_owned(),
            issue_revision: new_uuid_v7(now)?,
            previous_status: previous_status.to_owned(),
            status: status.to_owned(),
            actor_ref: request.actor.to_owned(),
            evidence: self.proof.references(),
            effect,
        })
    }
}

fn reconciliation_effect(request: &Request<'_>) -> Result<Effect, HiveError> {
    let reason_sha256 = request
        .reason_sha256
        .ok_or_else(workflow::unverified)?
        .to_owned();
    match request.operation {
        Operation::Cancel => Ok(Effect::Cancel { reason_sha256 }),
        Operation::Reopen => Ok(Effect::Reopen { reason_sha256 }),
        _ => Err(workflow::unverified()),
    }
}

impl Record {
    pub(super) fn valid_ids(&self) -> bool {
        is_uuid_v7(&self.transition_id)
            && is_uuid_v7(&self.issue_revision)
            && self.issue_revision != self.previous_issue_revision
            && self.transition_id != self.issue_revision
            && self
                .effect
                .reason_sha256()
                .is_none_or(crate::dolt::receipt_history::valid_sha256)
            && self.effect.claim().is_none_or(|(id, holder)| {
                is_uuid_v7(id)
                    && id != self.transition_id
                    && id != self.issue_revision
                    && workflow::valid_ref(holder)
            })
    }

    pub(super) fn require_new_ids(
        &self,
        db: &mut impl Queryable,
        commit: Option<&str>,
    ) -> Result<(), HiveError> {
        if !self.valid_ids() {
            return Err(workflow::unverified());
        }
        let at = as_of(commit)?;
        let reused: Option<u8> = db
            .exec_first(
                format!(
                    "SELECT 1 FROM dolt_diff_issue_updates{at}
                     WHERE from_id = ? OR to_id = ? LIMIT 1"
                ),
                (&self.transition_id, &self.transition_id),
            )
            .map_err(read_error)?;
        require_complete_history(db, reused.is_some())?;
        if let Some((claim, _)) = self.effect.claim() {
            let reused: Option<u8> = db
                .exec_first(
                    format!(
                        "SELECT 1 FROM dolt_diff_issue_claims{at}
                         WHERE from_claim_id = ? OR to_claim_id = ? LIMIT 1"
                    ),
                    (claim, claim),
                )
                .map_err(read_error)?;
            require_complete_history(db, reused.is_some())?;
        }
        Ok(())
    }

    pub(super) fn request<'a>(&'a self, workspace: &'a str) -> Request<'a> {
        Request {
            operation: self.effect.operation(),
            workspace,
            area: &self.area_id,
            issue: &self.issue_id,
            actor: &self.actor_ref,
            id: &self.request_id,
            expected: &self.previous_issue_revision,
            holder: self.effect.claim().map(|(_, holder)| holder).or_else(|| {
                self.effect
                    .stopped()
                    .map(|stopped| stopped.stop.holder_ref.as_str())
            }),
            stopped: self.effect.stopped(),
            result_evidence_ref: self.effect.result_evidence_ref(),
            epic: match &self.effect {
                Effect::SubmitEpic { submission } => Some(submission),
                _ => None,
            },
            review: match &self.effect {
                Effect::RequestChanges { review } | Effect::Accept { review } => Some(review),
                _ => None,
            },
            reason_sha256: self.effect.reason_sha256(),
        }
    }
}

fn require_complete_history(db: &mut impl Queryable, reused: bool) -> Result<(), HiveError> {
    if reused
        || db
            .query_first::<mysql::Row, _>("SHOW WARNINGS LIMIT 1")
            .map_err(read_error)?
            .is_some()
    {
        return Err(invalid_record(
            "The allocated transition or Claim ID could not be verified against retained history.",
        ));
    }
    Ok(())
}
