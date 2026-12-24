//! Read the selected command and bind its inputs before entering the writer.

use std::path::Path;

use super::{
    MAX_RESULT_BYTES, Operation, Request, Transition,
    evidence::{EpicSubmission, Evidence, Proof, ReviewBinding, RoutineTransition, Stopped},
    reconcile, valid_reason, valid_result, write_review,
};
use crate::cli::{
    IssueReleaseArgs, IssueReviewArgs, IssueStopArgs, IssueSubmitArgs, IssueSubmitEpicArgs,
    IssueTransitionArgs, IssueTransitionCommand,
};
use crate::dolt::{
    DoltSuccess, DoltTarget,
    context_evidence::read_evidence_bytes,
    is_uuid, is_uuid_v7,
    scope::ScopeRef,
    workflow,
    writes::{self, Decision, Kind, digest, invalid, valid_revision},
};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config::Candidate;
use crate::workspace::runtime::RuntimeTarget;

pub(in crate::dolt::issue::transition) enum Selection<'a> {
    Explicit {
        workspace: &'a Path,
        area: &'a str,
    },
    Resolved {
        workspace: &'a Candidate,
        target: RuntimeTarget<'a>,
        area: ScopeRef<'a>,
    },
}

enum Input<'a> {
    Select,
    Claim(&'a str),
    Reason(&'a str),
    Stopped {
        args: &'a IssueStopArgs,
        body: String,
        result_evidence_ref: Option<&'a str>,
    },
    Epic {
        body: String,
        evidence: &'a str,
    },
    Review {
        body: String,
        binding: ReviewBinding,
        args: &'a IssueReviewArgs,
    },
}

impl<'a> Input<'a> {
    fn read(command: &'a IssueTransitionCommand) -> Result<(Operation, Self), HiveError> {
        use IssueTransitionCommand as Command;
        Ok(match command {
            Command::Select(_) => (Operation::Select, Self::Select),
            Command::Claim(args) => (Operation::Claim, Self::Claim(&args.holder)),
            Command::Cancel(args) => (Operation::Cancel, Self::Reason(&args.reason)),
            Command::Reopen(args) => (Operation::Reopen, Self::Reason(&args.reason)),
            Command::Release(args) => (Operation::Release, release(args)?),
            Command::Recover(args) => (Operation::Recover, release(args)?),
            Command::Submit(args) => (Operation::Submit, submit(args)?),
            Command::SubmitEpic(args) => (Operation::SubmitEpic, submit_epic(args)?),
            Command::RequestChanges(args) => review(args, None)?,
            Command::Accept(args) => review(&args.review, Some(args))?,
        })
    }

    fn holder(&self) -> Option<&'a str> {
        match self {
            Self::Claim(holder) => Some(holder),
            Self::Stopped { args, .. } => Some(&args.claim_args.holder),
            _ => None,
        }
    }
}

fn submit_epic(args: &IssueSubmitEpicArgs) -> Result<Input<'_>, HiveError> {
    Ok(Input::Epic {
        body: read_submission(&args.evidence, &args.file)?,
        evidence: &args.evidence,
    })
}

fn review<'a>(
    args: &'a IssueReviewArgs,
    acceptance: Option<&crate::cli::IssueAcceptArgs>,
) -> Result<(Operation, Input<'a>), HiveError> {
    let operation = if acceptance.is_some() {
        Operation::Accept
    } else {
        Operation::RequestChanges
    };
    if !is_uuid_v7(&args.submission) || !workflow::valid_ref(&args.approval) {
        return Err(invalid(
            "Supply an exact submission UUIDv7 and a valid approval reference.",
        ));
    }
    let body = read_body(&args.file, operation.body_limit())?;
    let mut cancelled_child_ids = acceptance
        .map(|args| args.ack_cancelled_child.clone())
        .unwrap_or_default();
    cancelled_child_ids.sort_unstable();
    let binding = ReviewBinding {
        submission_id: args.submission.clone(),
        body_sha256: digest(body.as_bytes()),
        cancelled_child_ids,
    };
    if !binding.valid() {
        return Err(invalid(
            "Supply at most 256 distinct cancelled child UUIDv7s.",
        ));
    }
    Ok((
        operation,
        Input::Review {
            body,
            binding,
            args,
        },
    ))
}

fn release(args: &IssueReleaseArgs) -> Result<Input<'_>, HiveError> {
    if !valid_reason(&args.reason) {
        return Err(invalid(
            "Supply a nonblank reason of at most 1024 bytes without control characters.",
        ));
    }
    Ok(Input::Stopped {
        args: &args.stopped,
        body: args.reason.clone(),
        result_evidence_ref: None,
    })
}

fn submit(args: &IssueSubmitArgs) -> Result<Input<'_>, HiveError> {
    Ok(Input::Stopped {
        args: &args.stopped,
        body: read_submission(&args.evidence, &args.file)?,
        result_evidence_ref: Some(&args.evidence),
    })
}

fn read_submission(evidence: &str, file: &Path) -> Result<String, HiveError> {
    if !workflow::valid_ref(evidence) {
        return Err(invalid("Supply a valid result evidence reference."));
    }
    read_body(file, MAX_RESULT_BYTES)
}

fn read_body(path: &Path, limit: usize) -> Result<String, HiveError> {
    let bytes = read_evidence_bytes(path, limit).map_err(|error| {
        let message = match error.code {
            ErrorCode::ContextLimit => "The Issue body file exceeds its byte limit.",
            ErrorCode::InvalidArgument => {
                "Select a regular Issue body file without symlinks or parent traversal."
            }
            _ => "Could not read the Issue body file supplied with --file.",
        };
        HiveError::new(error.code, message)
    })?;
    let body = String::from_utf8(bytes).map_err(|_| invalid("The body file must be UTF-8."))?;
    if !valid_result(&body) {
        return Err(invalid(
            "Supply a nonblank UTF-8 body file without NUL bytes.",
        ));
    }
    Ok(body)
}

fn validate_scope_and_revision<'a>(
    args: &'a IssueTransitionArgs,
    area: &str,
    holder: Option<&str>,
) -> Result<&'a str, HiveError> {
    if !is_uuid_v7(area)
        || !is_uuid_v7(&args.issue)
        || !is_uuid(&args.request_id)
        || !workflow::valid_ref(&args.actor)
        || holder.is_some_and(|value| !workflow::valid_ref(value))
    {
        return Err(invalid(
            "Supply exact Area and Issue UUIDv7s, a request UUID, and valid actor and applicable holder references.",
        ));
    }
    args.if_match
        .split_once('=')
        .filter(|(issue, rev)| *issue == args.issue && valid_revision(rev))
        .map(|(_, rev)| rev)
        .ok_or_else(|| invalid("Supply one Issue revision as --if-match ISSUE=REV."))
}

pub(in crate::dolt::issue::transition) fn dispatch(
    selection: Selection<'_>,
    command: &IssueTransitionCommand,
) -> Result<DoltSuccess, HiveError> {
    let (operation, input) = Input::read(command)?;
    let args = command.args();
    let holder = input.holder();
    let explicit_workspace;
    let (workspace, target, area, area_source) = match selection {
        Selection::Explicit { workspace, area } => {
            let target = DoltTarget::parse(&args.target)?;
            explicit_workspace = crate::workspace::config::read_explicit(workspace)?;
            (&explicit_workspace, target.into(), area, None)
        }
        Selection::Resolved {
            workspace,
            target,
            area,
        } => (workspace, target, area.id, Some(area.source)),
    };
    let expected = validate_scope_and_revision(args, area, holder)?;
    // A file can also supply the observation needed to normalize a stopped
    // request. Read it exactly once, before deriving the fingerprint.
    let decision: Option<Decision<Evidence>> = args
        .review
        .evidence_file
        .as_deref()
        .map(writes::read_decision)
        .transpose()?;
    let mut review_args = None;
    let mut stopped = None;
    let mut result_evidence_ref = None;
    let mut epic = None;
    let mut review = None;
    let mut reason_sha256 = None;
    let body = match input {
        Input::Select | Input::Claim(_) => String::new(),
        Input::Reason(reason) => {
            reason_sha256 = Some(reconcile::reason_digest(reason)?);
            reason.to_owned()
        }
        Input::Stopped {
            args,
            body,
            result_evidence_ref: evidence,
        } => {
            stopped = Some(Stopped {
                stop: write_review::observation(workspace.workspace_id(), args, decision.as_ref())?,
                body_sha256: digest(body.as_bytes()),
            });
            result_evidence_ref = evidence;
            body
        }
        Input::Epic { body, evidence } => {
            epic = Some(EpicSubmission {
                result_evidence_ref: evidence.to_owned(),
                body_sha256: digest(body.as_bytes()),
            });
            body
        }
        Input::Review {
            body,
            binding,
            args,
        } => {
            review_args = Some(args);
            review = Some(binding);
            body
        }
    };
    let request = Request {
        operation,
        workspace: workspace.workspace_id(),
        area,
        issue: &args.issue,
        actor: &args.actor,
        id: &args.request_id,
        expected,
        holder,
        stopped: stopped.as_ref(),
        result_evidence_ref,
        epic: epic.as_ref(),
        review: review.as_ref(),
        reason_sha256: reason_sha256.as_deref(),
    };
    let execute = |fingerprint, proof| {
        let transition = Transition {
            area_source,
            fingerprint,
            request,
            proof,
            body,
        };
        writes::execute(workspace, target, &transition)
    };
    if let Some(role) = args.review.routine_role() {
        let review = review_args
            .map(|args| request.review_decision(args))
            .transpose()?;
        let approval_ref = review_args.map(|args| args.approval.clone());
        let fingerprint = request.fingerprint(
            approval_ref
                .as_deref()
                .zip(review.as_ref().map(|review| review.reviewed_at.as_str())),
        );
        let proof = Proof::Routine(Box::new(RoutineTransition {
            routine: writes::Routine::new(
                role,
                Kind::Transition(operation),
                request.workspace,
                request.actor,
                request.id,
                &fingerprint,
            ),
            approval_ref,
            review,
        }));
        return execute(fingerprint, proof);
    }
    let reviewed = |fingerprint, decision: Decision<Evidence>| {
        if decision.decision != "allow"
            || review_args.is_some_and(|args| args.approval != decision.evidence.authorization_ref)
        {
            return Err(workflow::unverified());
        }
        execute(fingerprint, Proof::Reviewed(Box::new(decision.evidence)))
    };
    let fingerprint = request.fingerprint(None);
    if let Some(decision) = decision {
        return reviewed(fingerprint, decision);
    }
    request
        .for_review(fingerprint, review_args)?
        .run(workspace, target, &args.review, reviewed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_file_errors_identify_the_input_and_keep_exit_codes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("review.md");
        let missing = read_body(&path, 4).unwrap_err();
        assert!(matches!(missing.code, ErrorCode::AuthorityUnverified));
        assert!(missing.to_string().contains("body file"));
        assert!(!missing.to_string().contains("evidence"));

        std::fs::write(&path, "text").unwrap();
        assert_eq!(read_body(&path, 4).unwrap(), "text");
        let oversized = read_body(&path, 3).unwrap_err();
        assert!(matches!(oversized.code, ErrorCode::ContextLimit));
        assert!(oversized.to_string().contains("body file"));
        assert!(oversized.to_string().contains("byte limit"));
    }
}
