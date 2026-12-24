//! Add a direct Issue membership and verify its effect at the receipt commit.

use crate::cli::ProjectAddIssueArgs;
use crate::dolt::{
    receipt_history::{HistoricalReceipt, verify_delta},
    scope::{require_active_area, require_active_area_at},
};
use crate::workspace::config::Candidate;
use crate::workspace::runtime::RuntimeTarget;

use super::*;

pub(in crate::dolt) const KIND: &str = "project.add-issue";
pub(in crate::dolt) const GRANTS: &[(&str, &str)] = &[
    ("issues", "UPDATE"),
    ("projects", "UPDATE"),
    ("project_issues", "INSERT"),
    ("operation_receipts", "INSERT"),
];
const ARCHIVED_AREA: &str = "Project membership requires active ancestry for the Issue's Area.";

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Membership {
    project_id: String,
    issue_id: String,
    area_id: String,
    expected_project_revision: String,
    expected_issue_revision: String,
}

impl Membership {
    fn valid(&self) -> bool {
        is_uuid_v7(&self.project_id)
            && is_uuid_v7(&self.issue_id)
            && self.project_id != self.issue_id
            && is_uuid_v7(&self.area_id)
            && valid_revision(&self.expected_project_revision)
            && valid_revision(&self.expected_issue_revision)
    }

    fn fingerprint(&self, workspace: &str, actor: &str) -> String {
        let payload = json!([
            1,
            KIND,
            workspace,
            actor,
            self.project_id,
            self.issue_id,
            self.area_id,
            self.expected_project_revision,
            self.expected_issue_revision,
        ]);
        digest(payload.to_string().as_bytes())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MemberResult {
    area_id: String,
    issue_id: String,
    issue_revision: String,
}

pub(in crate::dolt) fn transfer_target(
    result: serde_json::Value,
) -> Result<(Option<String>, String), HiveError> {
    use crate::error::pending_commit_uncertain as uncertain;

    // Structs can also deserialize from arrays. A stored membership must be an object.
    let row: ResultRow<serde_json::Value> =
        serde_json::from_value(result).map_err(|_| uncertain())?;
    if !row.membership.is_object() {
        return Err(uncertain());
    }
    let member: MemberResult = serde_json::from_value(row.membership).map_err(|_| uncertain())?;
    Ok((Some(member.area_id), row.project_id))
}

struct AddIssue<'a> {
    workspace: &'a str,
    actor: &'a str,
    request: &'a str,
    fingerprint: String,
    scope: Membership,
    proof: Proof<Membership>,
}

pub(super) fn write(
    workspace: &Candidate,
    target: RuntimeTarget<'_>,
    args: &ProjectAddIssueArgs,
) -> Result<DoltSuccess, HiveError> {
    let revision_error =
        || invalid("Supply exactly one --if-match PROJECT=REV and one --if-match ISSUE=REV.");
    let [first, second] = args.if_match.as_slice() else {
        return Err(revision_error());
    };
    let first = first.split_once('=').ok_or_else(revision_error)?;
    let second = second.split_once('=').ok_or_else(revision_error)?;
    let (project, issue) = if first.0 == args.project_id {
        (first, second)
    } else {
        (second, first)
    };
    if project.0 != args.project_id || issue.0 != args.issue_id {
        return Err(revision_error());
    }
    let scope = Membership {
        project_id: args.project_id.clone(),
        issue_id: args.issue_id.clone(),
        area_id: args.area.clone(),
        expected_project_revision: project.1.to_owned(),
        expected_issue_revision: issue.1.to_owned(),
    };
    if !scope.valid() {
        return Err(invalid(
            "Supply distinct exact Project and Issue UUIDv7s, an owning Area UUIDv7, and valid revisions.",
        ));
    }
    let request = &args.request;
    let workspace_id = workspace.workspace_id();
    let review = writes::review::Request {
        kind: Kind::ProjectAddIssue,
        actor: &request.actor,
        request_id: &request.request_id,
        fingerprint: scope.fingerprint(workspace_id, &request.actor),
        scope: json!({"membership": scope}),
        content: json!({}),
        effect: "Add one direct membership and advance both Project and Issue revisions.",
    };
    plan(
        workspace,
        target,
        request.caller,
        &args.review,
        review,
        scope.clone(),
        |fingerprint, proof| {
            let mutation = AddIssue {
                workspace: workspace_id,
                actor: &request.actor,
                request: &request.request_id,
                fingerprint,
                scope,
                proof,
            };
            writes::execute(workspace, target, &mutation)
        },
    )
}

impl Mutation for AddIssue<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::ProjectAddIssue,
            request_id: self.request,
            area_id: Some(&self.scope.area_id),
            record_id: Some(&self.scope.project_id),
            actor: self.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self.proof.membership() == &self.scope
            && self.proof.slug_assignment().is_none()
            && self.proof.verifies(
                Kind::ProjectAddIssue,
                self.workspace,
                self.actor,
                self.request,
                &self.fingerprint,
                now,
            )
        {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.proof, Kind::ProjectAddIssue)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let scope = &self.scope;
        let owners: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT i.area_id FROM issues AS OF '{commit}' i
                 JOIN areas AS OF '{commit}' a ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
                 WHERE CAST(i.id AS BINARY) = ? LIMIT 2"
                )
            },
            (&scope.issue_id,),
        )?;
        if owners != [scope.area_id.as_str()] {
            return Err(workflow::unverified());
        }
        let projects: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT id FROM projects AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 1"
                )
            },
            (&scope.project_id,),
        )?;
        if projects.is_empty() {
            return Err(HiveError::new(
                ErrorCode::NotFound,
                "The selected Project was not found.",
            ));
        }
        Ok(())
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        let scope = &self.scope;
        require_active_area(db, &scope.area_id, ARCHIVED_AREA)?;
        let issue: Option<(String, String)> = db
            .exec_first(
                "SELECT area_id, revision FROM issues WHERE CAST(id AS BINARY) = ?",
                (&scope.issue_id,),
            )
            .map_err(read_error)?;
        let project: Option<(String, String)> = db
            .exec_first(
                "SELECT status, revision FROM projects WHERE CAST(id AS BINARY) = ?",
                (&scope.project_id,),
            )
            .map_err(read_error)?;
        let (Some((owner, issue_revision)), Some((status, project_revision))) = (issue, project)
        else {
            return Err(workflow::unverified());
        };
        if owner != scope.area_id {
            return Err(workflow::unverified());
        }
        if issue_revision != scope.expected_issue_revision
            || project_revision != scope.expected_project_revision
        {
            return Err(stale());
        }
        if !crate::dolt::project::is_project_status(&status) {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The selected Project status is invalid.",
            ));
        }
        if status != "active" {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "Only an active Project accepts new members.",
            ));
        }
        let existing: Option<u8> = db
            .exec_first(
                "SELECT 1 FROM project_issues WHERE project_id = ? AND issue_id = ? LIMIT 1",
                (&scope.project_id, &scope.issue_id),
            )
            .map_err(read_error)?;
        if existing.is_some() {
            return Err(HiveError::new(
                ErrorCode::AlreadyExists,
                "The Issue is already a direct member of the Project.",
            ));
        }
        Ok(())
    }

    fn stage(
        &self,
        db: &mut Transaction<'_>,
        (): (),
        now: OffsetDateTime,
        _: &str,
    ) -> Result<StagedMutation, HiveError> {
        let scope = &self.scope;
        let project_revision = new_uuid_v7(now)?;
        let issue_revision = new_uuid_v7(now)?;
        db.exec_drop(
            "UPDATE projects SET revision = ?
             WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
            (
                &project_revision,
                &scope.project_id,
                &scope.expected_project_revision,
            ),
        )
        .map_err(read_error)?;
        if db.affected_rows() != 1 {
            return Err(stale());
        }
        db.exec_drop(
            "UPDATE issues SET revision = ?
             WHERE CAST(id AS BINARY) = ? AND CAST(area_id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
            (&issue_revision, &scope.issue_id, &scope.area_id, &scope.expected_issue_revision),
        ).map_err(read_error)?;
        if db.affected_rows() != 1 {
            return Err(stale());
        }
        db.exec_drop(
            "INSERT INTO project_issues (project_id, issue_id) VALUES (?, ?)",
            (&scope.project_id, &scope.issue_id),
        )
        .map_err(read_error)?;
        let result = ResultRow {
            version: 1,
            project_id: scope.project_id.clone(),
            project_revision,
            membership: MemberResult {
                area_id: scope.area_id.clone(),
                issue_id: scope.issue_id.clone(),
                issue_revision,
            },
            slug: None,
        };
        result.stage(Kind::ProjectAddIssue)
    }
}

pub(in crate::dolt) struct ScopedMembership {
    result: ResultRow<MemberResult>,
    membership: Membership,
}

pub(in crate::dolt) fn check_receipt(
    snapshot: &Snapshot,
    request: &str,
    area: Option<&str>,
    project: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedMembership, HiveError> {
    let (result, evidence): (ResultRow<MemberResult>, Proof<Membership>) = history::read_receipt(
        snapshot,
        Kind::ProjectAddIssue,
        request,
        project,
        actor,
        receipt,
    )?;
    let scope = evidence.membership();
    let member = &result.membership;
    if evidence.slug_assignment().is_some()
        || result.slug.is_some()
        || !scope.valid()
        || area != Some(scope.area_id.as_str())
        || scope.project_id != result.project_id
        || scope.area_id != member.area_id
        || scope.issue_id != member.issue_id
        || scope.expected_project_revision == result.project_revision
        || scope.expected_issue_revision == member.issue_revision
        || !is_uuid_v7(&member.issue_revision)
    {
        return Err(workflow::unverified());
    }
    Ok(ScopedMembership {
        result,
        membership: scope.clone(),
    })
}

impl ScopedMembership {
    pub(in crate::dolt) fn verify_effect(
        self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<writes::VerifiedReceipt, HiveError> {
        let base = &receipt.base_commit;
        let result = self.result;
        let member = &result.membership;
        verify_membership(
            snapshot,
            base,
            introduced,
            &result.project_revision,
            &self.membership,
            member,
        )?;
        if self
            .membership
            .fingerprint(&snapshot.workspace_id, &receipt.actor_ref)
            != receipt.fingerprint
        {
            return Err(workflow::unverified());
        }
        verify_delta(
            &mut snapshot.connection,
            base,
            introduced,
            &[
                ("issues", 0, 0, 1),
                ("operation_receipts", 1, 0, 0),
                ("project_issues", 1, 0, 0),
                ("projects", 0, 0, 1),
            ],
        )?;
        Ok(writes::VerifiedReceipt {
            scope: json!({
                "project_id": result.project_id,
                "area_id": member.area_id,
                "issue_id": member.issue_id,
            }),
            result: json!(result),
        })
    }
}

fn verify_membership(
    snapshot: &mut Snapshot,
    base: &str,
    introduced: &str,
    project_revision: &str,
    scope: &Membership,
    member: &MemberResult,
) -> Result<(), HiveError> {
    require_active_area_at(
        &mut snapshot.connection,
        &scope.area_id,
        base,
        ARCHIVED_AREA,
    )?;
    let slug_guard = if history::has_slug_column_at(snapshot, introduced)? {
        "AND (b.slug <=> a.slug)"
    } else {
        ""
    };
    let project: Vec<bool> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT CAST(b.revision AS BINARY) = ? AND CAST(a.revision AS BINARY) = ?
                AND CAST(b.name AS BINARY) = CAST(a.name AS BINARY)
                AND (CAST(b.description AS BINARY) <=> CAST(a.description AS BINARY))
                AND CAST(b.status AS BINARY) = 'active' AND CAST(a.status AS BINARY) = 'active'
                {slug_guard}
             FROM projects AS OF '{base}' b JOIN projects AS OF '{introduced}' a
                ON CAST(b.id AS BINARY) = CAST(a.id AS BINARY)
             WHERE CAST(b.id AS BINARY) = ? LIMIT 2"
            )
        },
        (
            &scope.expected_project_revision,
            project_revision,
            &scope.project_id,
        ),
    )?;
    let issue: Vec<bool> = snapshot.exec_rows(
        |_| format!(
            "SELECT CAST(b.revision AS BINARY) = ? AND CAST(a.revision AS BINARY) = ?
                AND CAST(b.area_id AS BINARY) = ? AND CAST(a.area_id AS BINARY) = ?
                AND b.number = a.number
                AND (CAST(b.parent_id AS BINARY) <=> CAST(a.parent_id AS BINARY))
                AND CAST(b.title AS BINARY) = CAST(a.title AS BINARY)
                AND (CAST(b.body AS BINARY) <=> CAST(a.body AS BINARY))
                AND (CAST(b.acceptance_criteria AS BINARY) <=> CAST(a.acceptance_criteria AS BINARY))
                AND CAST(b.type AS BINARY) = CAST(a.type AS BINARY)
                AND CAST(b.status AS BINARY) = CAST(a.status AS BINARY)
                AND (b.priority <=> a.priority)
                AND (CAST(b.hold_reason AS BINARY) <=> CAST(a.hold_reason AS BINARY))
                AND b.created_at = a.created_at AND b.updated_at = a.updated_at
                AND (b.closed_at <=> a.closed_at)
                AND (CAST(b.closed_by_ref AS BINARY) <=> CAST(a.closed_by_ref AS BINARY))
                AND (CAST(b.resolution_note AS BINARY) <=> CAST(a.resolution_note AS BINARY))
             FROM issues AS OF '{base}' b JOIN issues AS OF '{introduced}' a
                ON CAST(b.id AS BINARY) = CAST(a.id AS BINARY)
             WHERE CAST(b.id AS BINARY) = ? LIMIT 2"
        ),
        (&scope.expected_issue_revision, &member.issue_revision, &scope.area_id, &scope.area_id, &scope.issue_id),
    )?;
    let links: Vec<(bool, bool)> = snapshot.exec_rows(
        |_| format!(
            "SELECT EXISTS(SELECT 1 FROM project_issues AS OF '{base}' WHERE project_id = ? AND issue_id = ?),
                    EXISTS(SELECT 1 FROM project_issues AS OF '{introduced}'
                           WHERE CAST(project_id AS BINARY) = ? AND CAST(issue_id AS BINARY) = ?)"
        ),
        (&scope.project_id, &scope.issue_id, &scope.project_id, &scope.issue_id),
    )?;
    if project != [true] || issue != [true] || links != [(false, true)] {
        return Err(workflow::unverified());
    }
    Ok(())
}
