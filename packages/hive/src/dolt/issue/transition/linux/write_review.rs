//! Execution and review observations for lifecycle requests.

use serde_json::json;

use super::{
    Operation, Request,
    evidence::{Evidence, ReviewDecision, ReviewOutcome, StopEvidence, StopKind},
};
use crate::cli::{IssueReviewArgs, IssueStopArgs};
use crate::dolt::{
    context_resolve::observe_time,
    is_uuid_v7, workflow,
    writes::{self, Decision, Kind, digest, invalid},
};
use crate::error::HiveError;

pub(super) fn observation(
    workspace: &str,
    args: &IssueStopArgs,
    decision: Option<&Decision<Evidence>>,
) -> Result<StopEvidence, HiveError> {
    if !is_uuid_v7(&args.claim) || !workflow::valid_ref(&args.stop_evidence) {
        return Err(invalid(
            "Supply an exact Claim UUIDv7 and a valid stop evidence reference.",
        ));
    }
    if let Some(decision) = decision {
        return decision
            .evidence
            .stop
            .as_ref()
            .filter(|stop| stop.evidence_ref == args.stop_evidence && stop.claim_id == args.claim)
            .cloned()
            .ok_or_else(workflow::unverified);
    }
    let (Some(source), Some(observed)) = (&args.stop_source_ref, &args.stopped_at) else {
        return Err(invalid(
            "Supply the stop observation with --stop-source-ref and --stopped-at.",
        ));
    };
    Ok(StopEvidence {
        version: 1,
        kind: StopKind::ExecutionStopped,
        evidence_ref: args.stop_evidence.clone(),
        workspace_id: workspace.to_owned(),
        issue_id: args.claim_args.transition.issue.clone(),
        claim_id: args.claim.clone(),
        holder_ref: args.claim_args.holder.clone(),
        source_ref: source.clone(),
        observed_at: observed.clone(),
    })
}

impl<'a> Request<'a> {
    pub(super) fn review_decision(
        &self,
        args: &IssueReviewArgs,
    ) -> Result<ReviewDecision, HiveError> {
        let (Some(reviewer), Some(reviewed_at)) = (&args.reviewer_ref, &args.reviewed_at) else {
            return Err(invalid(
                "Supply the independent review with --reviewer-ref and --reviewed-at.",
            ));
        };
        let now = observe_time()?;
        if reviewer != self.actor || !workflow::parse_time(reviewed_at).is_some_and(|t| t <= now) {
            return Err(workflow::unverified());
        }
        Ok(ReviewDecision {
            binding: self.review.ok_or_else(workflow::unverified)?.clone(),
            outcome: match self.operation {
                Operation::Accept => ReviewOutcome::Accept,
                Operation::RequestChanges => ReviewOutcome::RequestChanges,
                _ => return Err(workflow::unverified()),
            },
            reviewer_ref: reviewer.clone(),
            reviewed_at: reviewed_at.clone(),
        })
    }

    pub(super) fn for_review(
        &self,
        fingerprint: String,
        acceptance: Option<&IssueReviewArgs>,
    ) -> Result<writes::review::Request<'a>, HiveError> {
        let mut scope = json!({
            "area_id": self.area, "issue_id": self.issue,
            "expected_issue_revision": self.expected, "holder_ref": self.holder,
        });
        let mut content = json!({});
        let effect = match self.operation {
            Operation::Select => "Move the backlog Issue to todo.",
            Operation::Claim => "Move the todo Issue to in-progress and create an exclusive Claim.",
            Operation::Release | Operation::Submit => {
                let stopped = self.stopped.ok_or_else(workflow::unverified)?;
                self.verify_observation(stopped, observe_time()?)?;
                if stopped.stop.holder_ref != self.actor {
                    return Err(workflow::unverified());
                }
                scope["stop"] = json!(stopped.stop);
                content = json!({
                    "body_sha256": stopped.body_sha256,
                    "result_evidence_ref": self.result_evidence_ref,
                });
                if self.operation == Operation::Release {
                    "Remove the stopped Claim, record the reason and return the Issue to todo."
                } else {
                    "Remove the stopped Claim and submit the result for review."
                }
            }
            Operation::Accept => {
                let args = acceptance.ok_or_else(workflow::unverified)?;
                scope["review"] = json!(self.review_decision(args)?);
                // Authorization is outside the v1 receipt fingerprint.
                content["approval_sha256"] = json!(digest(args.approval.as_bytes()));
                "Accept the exact submission and close the Issue as done. The issuer must be the independent reviewer and authorization must match --approval."
            }
            _ => return Err(invalid("This transition requires --evidence-file.")),
        };
        Ok(writes::review::Request {
            kind: Kind::Transition(self.operation),
            actor: self.actor,
            request_id: self.id,
            fingerprint,
            scope,
            content,
            effect,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::evidence::{Proof, ReviewBinding, RoutineTransition};
    use super::*;

    #[test]
    fn routine_review_binds_observation_and_cannot_be_supplied_as_a_decision() {
        let binding = ReviewBinding {
            submission_id: "01912345-0000-7000-8000-000000000005".into(),
            body_sha256: digest(b"synthetic outcome"),
            cancelled_child_ids: vec![],
        };
        let request = Request {
            operation: Operation::RequestChanges,
            workspace: "01912345-0000-7000-8000-000000000001",
            area: "01912345-0000-7000-8000-000000000002",
            issue: "01912345-0000-7000-8000-000000000003",
            actor: "reviewer",
            id: "01912345-0000-7000-8000-000000000004",
            expected: "rev",
            holder: None,
            stopped: None,
            result_evidence_ref: None,
            epic: None,
            review: Some(&binding),
            reason_sha256: None,
        };
        let at = "2026-01-02T00:00:00Z";
        let now = workflow::parse_time(at).unwrap();
        let fingerprint = request.fingerprint(Some(("review", at)));
        assert_ne!(request.fingerprint(None), fingerprint);
        assert_ne!(request.fingerprint(Some(("other", at))), fingerprint);
        assert_ne!(
            request.fingerprint(Some(("review", "2026-01-01T00:00:00Z"))),
            fingerprint
        );

        let proof = |reviewer: &str| {
            Proof::Routine(Box::new(RoutineTransition {
                routine: writes::Routine::new(
                    Kind::Transition(request.operation),
                    request.workspace,
                    request.actor,
                    request.id,
                    &fingerprint,
                ),
                approval_ref: Some("review".into()),
                review: Some(ReviewDecision {
                    binding: binding.clone(),
                    outcome: ReviewOutcome::RequestChanges,
                    reviewer_ref: reviewer.into(),
                    reviewed_at: at.into(),
                }),
            }))
        };
        let valid = proof(request.actor);
        assert!(request.verify(&valid, &fingerprint, now).is_ok());
        assert!(
            request
                .verify(&valid, &fingerprint, now - time::Duration::seconds(1))
                .is_err()
        );
        assert!(
            request
                .verify(&proof("different"), &fingerprint, now)
                .is_err()
        );
        let mut legacy = json!(valid);
        legacy["routine"].as_object_mut().unwrap().remove("caller");
        legacy["routine"]["version"] = json!(2);
        for (role, allowed) in [("drone", false), ("overlord", true)] {
            legacy["routine"]["role"] = json!(role);
            let proof = Proof::Routine(serde_json::from_value(legacy.clone()).unwrap());
            assert_eq!(request.verify(&proof, &fingerprint, now).is_ok(), allowed);
            assert_eq!(json!(proof.references())["role"], role);
        }
        let supplied = json!({"decision": "allow", "evidence": valid}).to_string();
        assert!(serde_json::from_str::<Decision<Evidence>>(&supplied).is_err());
    }
}
