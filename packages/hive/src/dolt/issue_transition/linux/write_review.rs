//! Operator-supplied observations for reviewable lifecycle requests.
use super::*;
use crate::cli::IssueAcceptArgs;
use crate::dolt::context_resolve::observe_time;

pub(super) fn observation(
    workspace: &str,
    args: &IssueStopArgs,
) -> Result<StopEvidence, HiveError> {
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
    pub(super) fn for_review(
        &self,
        fingerprint: String,
        acceptance: Option<&IssueAcceptArgs>,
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
                let (Some(reviewer), Some(reviewed_at)) = (&args.reviewer_ref, &args.reviewed_at)
                else {
                    return Err(invalid(
                        "Supply the independent review with --reviewer-ref and --reviewed-at.",
                    ));
                };
                let now = observe_time()?;
                if reviewer != self.actor
                    || !workflow::parse_time(reviewed_at).is_some_and(|t| t <= now)
                {
                    return Err(workflow::unverified());
                }
                scope["review"] = json!(ReviewDecision {
                    binding: self.review.ok_or_else(workflow::unverified)?.clone(),
                    outcome: ReviewOutcome::Accept,
                    reviewer_ref: reviewer.clone(),
                    reviewed_at: reviewed_at.clone(),
                });
                // Authorization is outside the v1 receipt fingerprint.
                content["approval_sha256"] = json!(digest(args.review.approval.as_bytes()));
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
