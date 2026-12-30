//! Workflow proofs and request bindings shared by the writer and receipt checks.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{Operation, Request};
use crate::dolt::{
    is_uuid_v7,
    receipt_history::{HistoricalReceipt, valid_sha256},
    workflow,
    writes::{self, Kind, digest},
};
use crate::error::HiveError;

#[derive(Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(untagged)]
pub(super) enum EvidenceRefs {
    Reviewed {
        authorization_ref: String,
        evidence_id: String,
        revision: String,
        source_ref: String,
        issuer_ref: String,
    },
    Routine {
        #[serde(flatten)]
        attribution: writes::Attribution,
        #[serde(skip_serializing_if = "Option::is_none")]
        approval_ref: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reviewed_at: Option<String>,
    },
}

const MAX_CANCELLED_CHILDREN: usize = 256;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EpicSubmission {
    pub(super) result_evidence_ref: String,
    pub(super) body_sha256: String,
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReviewBinding {
    pub(super) submission_id: String,
    pub(super) body_sha256: String,
    pub(super) cancelled_child_ids: Vec<String>,
}

impl ReviewBinding {
    pub(super) fn valid(&self) -> bool {
        is_uuid_v7(&self.submission_id)
            && valid_sha256(&self.body_sha256)
            && self.cancelled_child_ids.len() <= MAX_CANCELLED_CHILDREN
            && self.cancelled_child_ids.iter().all(|id| is_uuid_v7(id))
            && self
                .cancelled_child_ids
                .windows(2)
                .all(|ids| ids[0] < ids[1])
    }
}

#[derive(Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReviewOutcome {
    RequestChanges,
    Accept,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReviewDecision {
    pub(super) binding: ReviewBinding,
    pub(super) outcome: ReviewOutcome,
    pub(super) reviewer_ref: String,
    pub(super) reviewed_at: String,
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StopKind {
    ExecutionStopped,
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StopEvidence {
    pub(super) version: u8,
    pub(super) kind: StopKind,
    pub(super) evidence_ref: String,
    pub(super) workspace_id: String,
    pub(super) issue_id: String,
    pub(super) claim_id: String,
    pub(super) holder_ref: String,
    pub(super) source_ref: String,
    pub(super) observed_at: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum RecoveryRole {
    Owner,
    Reviewer,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RecoveryReview {
    role: RecoveryRole,
    reviewer_ref: String,
    reviewed_at: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Stopped {
    pub(super) stop: StopEvidence,
    pub(super) body_sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    version: u8,
    operation: Operation,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    // Reconciliation checks exact receipt bytes. Preserve the old explicit
    // null only when reading a historical record that contains it.
    #[serde(
        default,
        rename = "bot_id",
        deserialize_with = "legacy_null",
        skip_serializing_if = "Option::is_none"
    )]
    legacy_identity: Option<()>,
    area_id: String,
    issue_id: String,
    expected_issue_revision: String,
    holder_ref: Option<String>,
    pub(super) authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
    #[serde(
        default,
        deserialize_with = "optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) stop: Option<StopEvidence>,
    #[serde(
        default,
        deserialize_with = "optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    recovery_review: Option<RecoveryReview>,
    #[serde(
        default,
        deserialize_with = "optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    review: Option<ReviewDecision>,
}

fn legacy_null<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<()>, D::Error> {
    <()>::deserialize(deserializer).map(Some)
}

fn optional_object<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<&serde_json::value::RawValue>::deserialize(deserializer)?
        .map(workflow::parse_json_object)
        .transpose()
}

// Only historical receipts support both formats. External decisions always
// deserialize as v1 Evidence, including on agent calls.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Proof {
    Reviewed(Box<Evidence>),
    Routine(Box<RoutineTransition>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RoutineTransition {
    pub(super) routine: writes::Routine,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) approval_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) review: Option<ReviewDecision>,
}

impl Proof {
    pub(super) fn decode(version: u8, receipt: &HistoricalReceipt) -> Result<Self, HiveError> {
        match version {
            1 => receipt.decode_evidence().map(Self::Reviewed),
            2 | 3 => receipt.decode_evidence().map(Self::Routine),
            _ => return Err(workflow::unverified()),
        }
        .map_err(|_| workflow::unverified())
    }

    pub(super) fn version(&self) -> u8 {
        match self {
            Self::Reviewed(_) => 1,
            Self::Routine(evidence) => evidence.routine.version,
        }
    }

    pub(super) fn authorization_ref(&self) -> &str {
        match self {
            Self::Reviewed(evidence) => &evidence.authorization_ref,
            Self::Routine(evidence) => evidence.routine.authorization_ref(),
        }
    }

    pub(super) fn review(&self) -> Option<&ReviewDecision> {
        match self {
            Self::Reviewed(evidence) => evidence.review.as_ref(),
            Self::Routine(evidence) => evidence.review.as_ref(),
        }
    }

    pub(super) fn references(&self) -> EvidenceRefs {
        match self {
            Self::Reviewed(evidence) => EvidenceRefs::Reviewed {
                authorization_ref: evidence.authorization_ref.clone(),
                evidence_id: evidence.evidence_id.clone(),
                revision: evidence.revision.clone(),
                source_ref: evidence.source_ref.clone(),
                issuer_ref: evidence.issuer_ref.clone(),
            },
            Self::Routine(evidence) => EvidenceRefs::Routine {
                attribution: evidence.routine.attribution,
                approval_ref: evidence.approval_ref.clone(),
                reviewed_at: evidence
                    .review
                    .as_ref()
                    .map(|review| review.reviewed_at.clone()),
            },
        }
    }
}

impl Request<'_> {
    pub(super) fn fingerprint(&self, routine_review: Option<(&str, &str)>) -> String {
        let mut fields = vec![
            json!(1),
            json!(self.operation),
            json!(self.workspace),
            json!(self.area),
            json!(self.issue),
            json!(self.actor),
            json!(self.expected),
        ];
        if let Some(stopped) = self.stopped {
            fields.extend([
                json!(stopped.stop),
                json!(stopped.body_sha256),
                json!(self.result_evidence_ref),
            ]);
        } else if let Some(epic) = self.epic {
            fields.extend([json!(epic.result_evidence_ref), json!(epic.body_sha256)]);
        } else if let Some(review) = self.review {
            fields.extend([
                json!(review.submission_id),
                json!(review.body_sha256),
                json!(review.cancelled_child_ids),
            ]);
        } else {
            fields.push(json!(self.holder.or(self.reason_sha256)));
        }
        let original = digest(Value::Array(fields).to_string().as_bytes());
        // Reviewed v1 writes allow refreshed evidence. On a routine review
        // the observation itself is an explicit part of the request.
        match routine_review {
            Some((approval, at)) => {
                digest(json!([2, original, approval, at]).to_string().as_bytes())
            }
            None => original,
        }
    }

    pub(super) fn verify(
        &self,
        proof: &Proof,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        let evidence = match proof {
            Proof::Routine(evidence) => {
                if self.operation == Operation::Recover
                    || !evidence.routine.verifies(
                        Kind::Transition(self.operation),
                        self.workspace,
                        self.actor,
                        self.id,
                        fingerprint,
                    )
                    || evidence.approval_ref.is_some() != self.review.is_some()
                    || evidence
                        .approval_ref
                        .as_deref()
                        .is_some_and(|value| !workflow::valid_ref(value))
                {
                    return Err(workflow::unverified());
                }
                return self.verify_actions(self.actor, evidence.review.as_ref(), None, now);
            }
            Proof::Reviewed(evidence) => evidence,
        };
        if evidence.version != 1
            || evidence.operation != self.operation
            || evidence.workspace_id != self.workspace
            || evidence.area_id != self.area
            || evidence.issue_id != self.issue
            || evidence.actor_ref != self.actor
            || evidence.request_id != self.id
            || evidence.expected_issue_revision != self.expected
            || evidence.holder_ref.as_deref() != self.holder
            || evidence.fingerprint != fingerprint
            || evidence.withdrawn
            || self.stopped.map(|stopped| &stopped.stop) != evidence.stop.as_ref()
            || ![
                &evidence.authorization_ref,
                &evidence.evidence_id,
                &evidence.revision,
                &evidence.source_ref,
                &evidence.issuer_ref,
            ]
            .into_iter()
            .all(|value| workflow::valid_ref(value))
            || !matches!((workflow::parse_time(&evidence.valid_from), workflow::parse_time(&evidence.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
        {
            return Err(workflow::unverified());
        }
        self.verify_actions(
            &evidence.issuer_ref,
            evidence.review.as_ref(),
            evidence.recovery_review.as_ref(),
            now,
        )
    }

    fn verify_actions(
        &self,
        issuer: &str,
        review: Option<&ReviewDecision>,
        recovery: Option<&RecoveryReview>,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        if let Some(epic) = self.epic
            && (!workflow::valid_ref(&epic.result_evidence_ref) || !valid_sha256(&epic.body_sha256))
        {
            return Err(workflow::unverified());
        }
        match (self.review, review, self.operation) {
            (Some(binding), Some(review), Operation::RequestChanges | Operation::Accept)
                if binding.valid()
                    && binding == &review.binding
                    && (review.outcome == ReviewOutcome::Accept)
                        == (self.operation == Operation::Accept)
                    && (self.operation == Operation::Accept
                        || binding.cancelled_child_ids.is_empty())
                    && review.reviewer_ref == self.actor
                    && review.reviewer_ref == issuer
                    && workflow::parse_time(&review.reviewed_at)
                        .is_some_and(|time| time <= now) => {}
            (None, None, _) => {}
            _ => return Err(workflow::unverified()),
        }
        if let Some(stopped) = self.stopped {
            let observed = self.verify_observation(stopped, now)?;
            match (self.operation, recovery) {
                (Operation::Recover, Some(review))
                    if review.reviewer_ref == issuer
                        && workflow::parse_time(&review.reviewed_at)
                            .is_some_and(|time| observed <= time && time <= now) => {}
                (Operation::Release | Operation::Submit, None)
                    if self.actor == stopped.stop.holder_ref => {}
                _ => return Err(workflow::unverified()),
            }
        } else if recovery.is_some() {
            return Err(workflow::unverified());
        }
        Ok(())
    }

    pub(super) fn verify_observation(
        &self,
        stopped: &Stopped,
        now: OffsetDateTime,
    ) -> Result<OffsetDateTime, HiveError> {
        let stop = &stopped.stop;
        if stop.version != 1
            || stop.workspace_id != self.workspace
            || stop.issue_id != self.issue
            || Some(stop.holder_ref.as_str()) != self.holder
            || !is_uuid_v7(&stop.claim_id)
            || ![&stop.holder_ref, &stop.source_ref, &stop.evidence_ref]
                .into_iter()
                .all(|value| workflow::valid_ref(value))
            || self
                .result_evidence_ref
                .is_some_and(|value| !workflow::valid_ref(value) || value == stop.evidence_ref)
            || !valid_sha256(&stopped.body_sha256)
        {
            return Err(workflow::unverified());
        }
        let observed = workflow::parse_time(&stop.observed_at).ok_or_else(workflow::unverified)?;
        if observed > now {
            return Err(workflow::unverified());
        }
        Ok(observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconciliation_preserves_the_exact_historical_null_without_accepting_an_id() {
        let fields = json!({
            "version": 1, "operation": "issue.cancel", "workspace_id": "workspace",
            "request_id": "request", "fingerprint": "digest", "actor_ref": "actor",
            "area_id": "area", "issue_id": "task", "expected_issue_revision": "before",
            "holder_ref": null, "authorization_ref": "approval", "evidence_id": "evidence",
            "revision": "r1", "source_ref": "source", "issuer_ref": "issuer",
            "valid_from": "2026-01-01T00:00:00Z", "expires_at": "2026-01-02T00:00:00Z",
            "withdrawn": false
        });
        let current = serde_json::from_value::<Evidence>(fields).unwrap();
        let encoded = serde_json::to_string(&current).unwrap();
        assert!(!encoded.contains("bot_id"));
        let previous = encoded.replace(r#""area_id":"#, r#""bot_id":null,"area_id":"#);
        let decoded = serde_json::from_str::<Evidence>(&previous).unwrap();
        assert_eq!(serde_json::to_string(&decoded).unwrap(), previous);
        let invalid = previous.replace(r#""bot_id":null"#, r#""bot_id":"other""#);
        assert!(serde_json::from_str::<Evidence>(&invalid).is_err());
    }
}
