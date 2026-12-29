//! In-memory lifecycle rules shared by writes and historical receipt verification.
//! Database-backed readiness and mutation stay with the transaction owner.

use super::{Claim, Issue, Operation, Request, claim_mismatch, invalid_record, stale, workflow};
use crate::dolt::{
    records::{IssueStatus, is_issue_type},
    writes::valid_revision,
};
use crate::error::{ErrorCode, HiveError};
use time::OffsetDateTime;

impl Operation {
    pub(super) fn next_status(self, previous: &str) -> Option<&'static str> {
        match (self, IssueStatus::parse(previous)?) {
            (Self::Select, IssueStatus::Backlog) => Some("todo"),
            (Self::Claim, IssueStatus::Todo) => Some("in-progress"),
            (Self::Release | Self::Recover, IssueStatus::InProgress) => Some("todo"),
            (Self::Submit, IssueStatus::InProgress) => Some("review"),
            (Self::SubmitEpic, IssueStatus::Todo) => Some("review"),
            (Self::RequestChanges, IssueStatus::Review) => Some("todo"),
            (Self::Accept, IssueStatus::Review) => Some("done"),
            (Self::Cancel, IssueStatus::Backlog | IssueStatus::Todo | IssueStatus::Review) => {
                Some("cancelled")
            }
            (Self::Reopen, IssueStatus::Done | IssueStatus::Cancelled) => Some("todo"),
            _ => None,
        }
    }
}

impl Request<'_> {
    pub(super) fn check_issue(&self, issue: &Issue) -> Result<(), HiveError> {
        if issue.area != self.area {
            return Err(workflow::unverified());
        }
        let status = IssueStatus::parse(&issue.status);
        if status.is_none() || !valid_revision(&issue.revision) || !is_issue_type(&issue.kind) {
            return Err(invalid_record("The Task lifecycle metadata is invalid."));
        }
        if issue.claimed && self.stopped.is_none() {
            return Err(HiveError::new(
                ErrorCode::ClaimConflict,
                "The Task already has an active Claim. Wait for verified stop and task release or reviewed task recover before claiming it again.",
            ));
        }
        if status == Some(IssueStatus::InProgress) && !issue.claimed {
            return Err(invalid_record("An in-progress Task is missing its Claim."));
        }
        if issue.revision != self.expected {
            return Err(stale());
        }
        if self.operation.next_status(&issue.status).is_none()
            || match self.operation {
                Operation::SubmitEpic => issue.kind != "epic",
                Operation::Claim | Operation::Release | Operation::Recover | Operation::Submit => {
                    issue.kind == "epic"
                }
                _ => false,
            }
        {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "The current Task state or type does not permit this transition. Check task show for the current status and next steps.",
            ));
        }
        if !issue.valid_metadata
            || (!status.is_some_and(IssueStatus::is_terminal) && !issue.open_fields)
            || issue
                .hold
                .as_deref()
                .is_some_and(|hold| hold.trim().is_empty() || hold.chars().any(char::is_control))
        {
            return Err(invalid_record("The Task has invalid open-state metadata."));
        }
        if self.operation == Operation::Select && !issue.acceptance {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "Supply nonblank acceptance criteria with task update --acceptance-file before task select.",
            ));
        }
        Ok(())
    }

    pub(super) fn check_stop(
        &self,
        claim: Option<&Claim>,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        let stop = &self.stopped.ok_or_else(workflow::unverified)?.stop;
        let claim = claim
            .filter(|claim| claim.id == stop.claim_id && claim.holder == stop.holder_ref)
            .ok_or_else(claim_mismatch)?;
        let acquired = workflow::parse_time(&claim.acquired_at).ok_or_else(workflow::unverified)?;
        if !workflow::parse_time(&stop.observed_at)
            .is_some_and(|time| acquired <= time && time <= now)
        {
            return Err(workflow::unverified());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Operation;

    #[test]
    fn cancellation_cannot_bypass_claim_release() {
        use Operation::{Cancel, Recover, Release, Reopen};
        assert_eq!(Cancel.next_status("in-progress"), None);
        for stop in [Recover, Release] {
            let released = stop.next_status("in-progress").unwrap();
            assert_eq!(released, "todo");
            assert_eq!(Cancel.next_status(released), Some("cancelled"));
        }
        for closed in ["cancelled", "done"] {
            assert_eq!(Cancel.next_status(closed), None);
            assert_eq!(Reopen.next_status(closed), Some("todo"));
        }
        assert_eq!(Reopen.next_status("review"), None);
    }
}
