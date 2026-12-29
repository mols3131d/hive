//! Read Issue and Claim state and check readiness at the live or historical base.

use mysql::prelude::Queryable;

use super::{Operation, Request, invalid_record};
use crate::dolt::{
    MAX_ROWS_PER_TABLE, is_commit_hash, is_uuid_v7,
    issue::readiness::{Blocker, NON_WHITESPACE},
    read_error,
    records::{IssueStatus, is_issue_type},
    scope::{require_active_area, require_active_area_at},
    workflow,
    writes::valid_revision,
};
use crate::error::{ErrorCode, HiveError};

pub(super) struct Issue {
    pub(super) area: String,
    pub(super) kind: String,
    pub(super) status: String,
    pub(super) revision: String,
    pub(super) updated_at: String,
    pub(super) acceptance: bool,
    pub(super) hold: Option<String>,
    pub(super) claimed: bool,
    pub(super) valid_metadata: bool,
    pub(super) open_fields: bool,
    pub(super) unchanged_fields: String,
    pub(super) closed_at: Option<String>,
    pub(super) closed_by: Option<String>,
    pub(super) resolution_digest: Option<String>,
}

pub(super) fn as_of(commit: Option<&str>) -> Result<String, HiveError> {
    match commit {
        None => Ok(String::new()),
        Some(commit) if is_commit_hash(commit) => Ok(format!(" AS OF '{commit}'")),
        _ => Err(workflow::unverified()),
    }
}

impl Issue {
    pub(super) fn read(
        db: &mut impl Queryable,
        issue: &str,
        commit: Option<&str>,
    ) -> Result<Self, HiveError> {
        let at = as_of(commit)?;
        // Dolt 2.7.6 cannot put out-of-line TEXT directly in JSON_ARRAY.
        // Compare the unchanged text by byte digest, keeping NULL distinct.
        let (area, kind, status, revision, updated_at, acceptance, hold, claimed, valid_metadata,
            open_fields, unchanged_fields, closure): (_, _, _, _, _, _, _, _, _, _, _, String) =
            db.exec_first(
                format!(
                    "SELECT i.area_id, i.type, i.status, i.revision,
                     DATE_FORMAT(i.updated_at, '%Y-%m-%dT%H:%i:%s.%fZ'),
                     COALESCE(i.acceptance_criteria REGEXP ?, FALSE), i.hold_reason,
                     EXISTS(SELECT 1 FROM issue_claims{at} c WHERE c.issue_id = i.id),
                     i.number > 0 AND i.title REGEXP ? AND YEAR(i.created_at) > 0 AND YEAR(i.updated_at) > 0
                         AND (i.priority IS NULL OR i.priority BETWEEN 0 AND 3),
                     i.closed_at IS NULL AND i.closed_by_ref IS NULL AND i.resolution_note IS NULL,
                     JSON_ARRAY(i.number, i.parent_id, i.title, LOWER(SHA2(CAST(i.body AS BINARY), 256)),
                                LOWER(SHA2(CAST(i.acceptance_criteria AS BINARY), 256)), i.priority,
                                LOWER(SHA2(CAST(i.hold_reason AS BINARY), 256)), i.created_at),
                     JSON_ARRAY(DATE_FORMAT(i.closed_at, '%Y-%m-%dT%H:%i:%s.%fZ'), i.closed_by_ref,
                                LOWER(SHA2(CAST(i.resolution_note AS BINARY), 256)))
                     FROM issues{at} i WHERE CAST(i.id AS BINARY) = ?"
                ),
                (NON_WHITESPACE, NON_WHITESPACE, issue),
            ).map_err(read_error)?.ok_or_else(|| invalid_record("The exact Task is missing."))?;
        let (closed_at, closed_by, resolution_digest) =
            serde_json::from_str(&closure).map_err(|_| workflow::unverified())?;
        Ok(Self {
            area,
            kind,
            status,
            revision,
            updated_at,
            acceptance,
            hold,
            claimed,
            valid_metadata,
            open_fields,
            unchanged_fields,
            closed_at,
            closed_by,
            resolution_digest,
        })
    }
}

pub(in crate::dolt) struct Claim {
    pub(in crate::dolt) id: String,
    pub(in crate::dolt) holder: String,
    pub(super) acquired_at: String,
}

impl Claim {
    pub(in crate::dolt) fn read(
        db: &mut impl Queryable,
        issue: &str,
        commit: Option<&str>,
    ) -> Result<Option<Self>, HiveError> {
        let at = as_of(commit)?;
        let rows: Vec<(String, String, String, String)> = db
            .exec(
                format!(
                    "SELECT issue_id, claim_id, holder_ref,
                     DATE_FORMAT(acquired_at, '%Y-%m-%dT%H:%i:%s.%fZ')
                     FROM issue_claims{at} WHERE issue_id = ? LIMIT 2"
                ),
                (issue,),
            )
            .map_err(read_error)?;
        let mut rows = rows.into_iter();
        let Some((owner, id, holder, acquired_at)) = rows.next() else {
            return Ok(None);
        };
        if rows.next().is_some()
            || owner != issue
            || !is_uuid_v7(&id)
            || !workflow::valid_ref(&holder)
            || workflow::parse_time(&acquired_at).is_none()
        {
            return Err(invalid_record(
                "The Task has invalid or ambiguous Claim metadata.",
            ));
        }
        Ok(Some(Self {
            id,
            holder,
            acquired_at,
        }))
    }
}

impl Request<'_> {
    pub(super) fn check_readiness(
        &self,
        db: &mut impl Queryable,
        issue: &Issue,
        commit: Option<&str>,
    ) -> Result<(), HiveError> {
        if matches!(self.operation, Operation::Release | Operation::Recover) {
            return Ok(());
        }
        let archived = "The Task's Area ancestry is archived.";
        let active = match commit {
            Some(commit) => require_active_area_at(db, self.area, commit, archived),
            None => require_active_area(db, self.area, archived),
        };
        if !matches!(
            self.operation,
            Operation::Claim | Operation::Submit | Operation::SubmitEpic | Operation::Accept
        ) {
            return active;
        }
        let mut blockers = Vec::new();
        match active {
            Err(error) if matches!(error.code, ErrorCode::InvalidTransition) => {
                blockers.push(Blocker::ArchivedArea)
            }
            other => other?,
        }
        if self.operation == Operation::Claim && issue.hold.is_some() {
            blockers.push(Blocker::Hold);
        }
        let at = as_of(commit)?;
        type PrerequisiteRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            bool,
        );
        let prerequisites: Vec<PrerequisiteRow> = db.exec(
            format!(
                "SELECT d.issue_id, d.prerequisite_id, p.type, p.status, p.revision,
                 a.id, p.closed_by_ref,
                 COALESCE(CASE WHEN CAST(p.status AS BINARY) IN ('done', 'cancelled')
                    THEN YEAR(p.closed_at) > 0 AND p.resolution_note REGEXP ?
                    ELSE p.closed_at IS NULL AND p.closed_by_ref IS NULL AND p.resolution_note IS NULL
                 END, FALSE),
                 EXISTS(SELECT 1 FROM issue_claims{at} c WHERE c.issue_id = p.id)
                 FROM issue_dependencies{at} d LEFT JOIN issues{at} p
                 ON CAST(p.id AS BINARY) = CAST(d.prerequisite_id AS BINARY)
                 LEFT JOIN areas{at} a ON CAST(a.id AS BINARY) = CAST(p.area_id AS BINARY)
                 WHERE d.issue_id = ? LIMIT ?"
            ),
            (NON_WHITESPACE, self.issue, MAX_ROWS_PER_TABLE + 1),
        ).map_err(read_error)?;
        if prerequisites.len() > MAX_ROWS_PER_TABLE {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Task exceeds the prerequisite read limit.",
            ));
        }
        let mut unmet = false;
        for (owner, prerequisite, kind, status, revision, area, reviewer, valid_closure, claimed) in
            prerequisites
        {
            let status = status.as_deref().and_then(IssueStatus::parse);
            if owner != self.issue
                || prerequisite == self.issue
                || !is_uuid_v7(&prerequisite)
                || !kind.as_deref().is_some_and(is_issue_type)
                || !revision.as_deref().is_some_and(valid_revision)
                || status.is_none()
                || !area.as_deref().is_some_and(is_uuid_v7)
                || !valid_closure
                || (status.is_some_and(IssueStatus::is_terminal)
                    && !reviewer.as_deref().is_some_and(workflow::valid_ref))
                || (status == Some(IssueStatus::InProgress) && kind.as_deref() == Some("epic"))
                || claimed != (status == Some(IssueStatus::InProgress))
            {
                return Err(invalid_record(
                    "The Task has a missing or invalid prerequisite.",
                ));
            }
            unmet |= status != Some(IssueStatus::Done);
        }
        if unmet {
            blockers.push(Blocker::PrerequisiteNotDone);
        }
        if !blockers.is_empty() {
            return Err(HiveError::blocked(blockers));
        }
        if matches!(self.operation, Operation::SubmitEpic | Operation::Accept) {
            self.check_children(db, &at)?;
        }
        Ok(())
    }

    fn check_children(&self, db: &mut impl Queryable, at: &str) -> Result<(), HiveError> {
        type Child = (
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            bool,
            bool,
        );
        let children: Vec<Child> = db
            .exec(
                format!(
                    "SELECT c.id, c.type, c.status, c.revision, a.id, c.closed_by_ref,
                    COALESCE(YEAR(c.closed_at) > 0 AND c.resolution_note REGEXP ?, FALSE),
                    EXISTS(SELECT 1 FROM issue_claims{at} cl WHERE cl.issue_id = c.id)
                 FROM issues{at} c LEFT JOIN areas{at} a
                    ON CAST(a.id AS BINARY) = CAST(c.area_id AS BINARY)
                 WHERE CAST(c.parent_id AS BINARY) = ? LIMIT ?"
                ),
                (NON_WHITESPACE, self.issue, MAX_ROWS_PER_TABLE + 1),
            )
            .map_err(read_error)?;
        if children.len() > MAX_ROWS_PER_TABLE {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Task exceeds the child read limit.",
            ));
        }
        let mut cancelled = Vec::new();
        for (id, kind, status, revision, area, reviewer, closed, claimed) in children {
            let status = IssueStatus::parse(&status).ok_or_else(|| {
                invalid_record("An immediate child has an invalid lifecycle state.")
            })?;
            if id == self.issue
                || !is_uuid_v7(&id)
                || !is_issue_type(&kind)
                || !valid_revision(&revision)
                || !area.as_deref().is_some_and(is_uuid_v7)
            {
                return Err(invalid_record(
                    "An immediate child has invalid Task metadata.",
                ));
            }
            if !status.is_terminal() {
                return Err(HiveError::new(
                    ErrorCode::InvalidTransition,
                    "An immediate child is unresolved. Check the children with task show and resolve each before submission or acceptance.",
                ));
            }
            if claimed || !closed || !reviewer.as_deref().is_some_and(workflow::valid_ref) {
                return Err(invalid_record(
                    "An immediate child has invalid closure or Claim metadata.",
                ));
            }
            if status == IssueStatus::Cancelled {
                cancelled.push(id);
            }
        }
        if let Some(review) = self.review {
            cancelled.sort_unstable();
            if review.cancelled_child_ids != cancelled {
                return Err(HiveError::new(
                    ErrorCode::InvalidTransition,
                    "Repeat --ack-cancelled-child for exactly the cancelled immediate children in the reviewed scope change.",
                ));
            }
        }
        Ok(())
    }
}
