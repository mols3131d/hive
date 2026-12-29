use mysql::prelude::Queryable;
use serde_json::json;
use time::OffsetDateTime;

use super::{
    CommonOptions, DoltSuccess, ErrorCode, HiveError, IssueNoteArgs,
    fingerprint::{KIND, MAX_BODY_BYTES, NoteFingerprint},
    receipt::{NoteProof, NoteResult},
};
use crate::dolt::{
    DoltTarget, Snapshot,
    context_evidence::read_evidence_bytes,
    is_uuid, is_uuid_v7, read_error,
    scope::require_active_area,
    workflow,
    writes::{
        self, Kind, Mutation, Proof, StagedMutation, WriteIdentity, digest, invalid, new_uuid_v7,
    },
};

struct Request<'a> {
    args: &'a IssueNoteArgs,
    area: &'a str,
    workspace: &'a str,
    expected: &'a str,
    body: String,
    body_sha256: String,
    fingerprint: String,
}

pub(super) fn write(
    common: &CommonOptions,
    args: &IssueNoteArgs,
) -> Result<DoltSuccess, HiveError> {
    let target = DoltTarget::parse(&args.target)?;
    let workspace = crate::workspace::config::read_explicit(
        common.workspace.as_deref().expect("validated workspace"),
    )?;
    let area = args
        .area
        .as_deref()
        .ok_or_else(|| invalid("Select an exact Area UUIDv7."))?;
    write_resolved(&workspace, target.into(), args, area)
}

pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    args: &IssueNoteArgs,
    area: &str,
) -> Result<DoltSuccess, HiveError> {
    let request = Request::read(args, workspace.workspace_id(), area)?;
    writes::review::Request {
        kind: Kind::Note,
        actor: &args.actor,
        request_id: &args.request_id,
        fingerprint: request.fingerprint,
        scope: json!({
            "area_id": area, "issue_id": args.issue, "expected_issue_revision": request.expected,
            "claim_id": args.claim,
        }),
        content: json!({"kind": args.kind, "body_sha256": request.body_sha256}),
        effect: "Append one holder note and advance the Task revision. Keep the Claim.",
    }
    .run_routine(workspace, target, &args.review, |fingerprint, decision| {
        let request = Request {
            fingerprint,
            ..request
        };
        writes::execute(workspace, target, &Note { request, decision })
    })
}

impl<'a> Request<'a> {
    fn read(args: &'a IssueNoteArgs, workspace: &'a str, area: &'a str) -> Result<Self, HiveError> {
        let expected = args
            .if_match
            .split_once('=')
            .filter(|(id, revision)| {
                *id == args.issue && revision.chars().count() <= 36 && workflow::valid_ref(revision)
            })
            .map(|(_, revision)| revision)
            .ok_or_else(|| invalid("Supply one Task revision as --if-match TASK=REV."))?;
        if ![area, &args.issue, &args.claim].into_iter().all(is_uuid_v7)
            || !is_uuid(&args.request_id)
            || !workflow::valid_ref(&args.actor)
        {
            return Err(invalid(
                "Select exact Area, Task and Claim UUIDv7s, a request UUID and an actor reference.",
            ));
        }
        let body_bytes = read_evidence_bytes(&args.file, MAX_BODY_BYTES).map_err(|error| {
            let message = if matches!(error.code, ErrorCode::ContextLimit) {
                "The Task note exceeds the supported byte limit."
            } else {
                "Could not read the explicit regular Task note file."
            };
            HiveError::new(error.code, message)
        })?;
        let body =
            String::from_utf8(body_bytes).map_err(|_| invalid("The Task note must be UTF-8."))?;
        if body.trim().is_empty() {
            return Err(invalid("The Task note must have a body."));
        }
        let body_sha256 = digest(body.as_bytes());
        let fingerprint = NoteFingerprint {
            workspace_id: workspace,
            area_id: area,
            issue_id: &args.issue,
            actor_ref: &args.actor,
            claim_id: Some(&args.claim),
            expected_issue_revision: expected,
            note_kind: &args.kind,
        }
        .with_body_digest(&body_sha256);
        Ok(Self {
            args,
            area,
            workspace,
            expected,
            body,
            body_sha256,
            fingerprint,
        })
    }

    fn verify_decision(&self, decision: &NoteProof, now: OffsetDateTime) -> Result<(), HiveError> {
        let e = match decision {
            Proof::Routine { routine, scope } => {
                return (scope.area_id == self.area
                    && scope.issue_id == self.args.issue
                    && scope.expected_issue_revision == self.expected
                    && scope.claim_id == self.args.claim
                    && routine.verifies(
                        Kind::Note,
                        self.workspace,
                        &self.args.actor,
                        &self.args.request_id,
                        &self.fingerprint,
                    ))
                .then_some(())
                .ok_or_else(workflow::unverified);
            }
            Proof::Reviewed(e) => e,
        };
        if e.version != 1
            || e.operation != KIND
            || e.workspace_id != self.workspace
            || e.request_id != self.args.request_id
            || e.fingerprint != self.fingerprint
            || e.actor_ref != self.args.actor
            || e.area_id != self.area
            || e.issue_id != self.args.issue
            || e.expected_issue_revision != self.expected
            || e.claim_id.as_deref() != Some(self.args.claim.as_str())
            || e.bot_id.is_some()
            || e.withdrawn
            || ![
                &e.authorization_ref,
                &e.evidence_id,
                &e.revision,
                &e.source_ref,
                &e.issuer_ref,
            ]
            .into_iter()
            .all(|value| workflow::valid_ref(value))
            || !matches!((workflow::parse_time(&e.valid_from), workflow::parse_time(&e.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
        {
            return Err(workflow::unverified());
        }
        Ok(())
    }
}

fn scope_at(snapshot: &mut Snapshot, request: &Request<'_>) -> Result<(), HiveError> {
    let owners: Vec<String> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT i.area_id FROM issues AS OF '{commit}' i
             JOIN areas AS OF '{commit}' a ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
             WHERE CAST(i.id AS BINARY) = ? LIMIT 2"
            )
        },
        (&request.args.issue,),
    )?;
    if matches!(owners.as_slice(), [area] if area == request.area) {
        Ok(())
    } else {
        Err(workflow::unverified())
    }
}

fn guard_issue(db: &mut impl Queryable, request: &Request<'_>) -> Result<(), HiveError> {
    let args = request.args;
    let issue: Option<(String, String, String, String)> = db
        .exec_first(
            "SELECT i.area_id, i.revision, i.status, i.type FROM issues i
         JOIN areas a ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
         WHERE CAST(i.id AS BINARY) = ?",
            (&args.issue,),
        )
        .map_err(read_error)?;
    let claim: Option<(String, String)> = db
        .exec_first(
            "SELECT claim_id, holder_ref FROM issue_claims WHERE CAST(issue_id AS BINARY) = ?",
            (&args.issue,),
        )
        .map_err(read_error)?;
    verify_issue(issue, claim, request)?;
    require_active_area(
        db,
        request.area,
        "A Task note requires active Area ancestry.",
    )
}

fn verify_issue(
    issue: Option<(String, String, String, String)>,
    claim: Option<(String, String)>,
    request: &Request<'_>,
) -> Result<(), HiveError> {
    let Some((_, revision, status, kind)) = issue.filter(|row| row.0 == request.area) else {
        return Err(workflow::unverified());
    };
    if revision != request.expected {
        return Err(HiveError::new(
            ErrorCode::StaleRevision,
            "The Task revision changed.",
        ));
    }
    if status != "in-progress" || !matches!(kind.as_str(), "feature" | "task" | "bug") {
        return Err(HiveError::new(
            ErrorCode::InvalidTransition,
            "A Task note requires an in-progress executable Task.",
        ));
    }
    if !matches!(claim, Some((id, holder)) if id == request.args.claim && holder == request.args.actor)
    {
        return Err(HiveError::new(
            ErrorCode::ClaimMismatch,
            "The exact active Claim and holder are required. Check task show and verify the holder with operation show before adding a note.",
        ));
    }
    Ok(())
}

struct Note<'a> {
    request: Request<'a>,
    decision: NoteProof,
}

impl Mutation for Note<'_> {
    type Guard = ();

    fn routine(&self) -> Option<&writes::Routine> {
        self.decision.routine()
    }

    fn identity(&self) -> WriteIdentity<'_> {
        let args = self.request.args;
        WriteIdentity {
            kind: Kind::Note,
            request_id: &args.request_id,
            area_id: Some(self.request.area),
            record_id: Some(&args.issue),
            actor: &args.actor,
            fingerprint: &self.request.fingerprint,
            authorization_ref: self.decision.authorization_ref(|e| &e.authorization_ref),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        self.request.verify_decision(&self.decision, now)
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.decision, Kind::Note)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        scope_at(snapshot, &self.request)
    }

    fn guard(&self, db: &mut mysql::Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        guard_issue(db, &self.request)
    }

    fn stage(
        &self,
        tx: &mut mysql::Transaction<'_>,
        _: (),
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError> {
        let request = &self.request;
        let args = request.args;
        let result = NoteResult {
            version: 1,
            area_id: request.area.to_owned(),
            issue_id: args.issue.clone(),
            note_id: new_uuid_v7(now)?,
            issue_revision: new_uuid_v7(now)?,
        };
        tx.exec_drop(
            "UPDATE issues SET revision = ?, updated_at = ?
         WHERE CAST(id AS BINARY) = ? AND CAST(area_id AS BINARY) = ?
           AND CAST(revision AS BINARY) = ? AND status = 'in-progress'",
            (
                &result.issue_revision,
                sql_time,
                &args.issue,
                request.area,
                request.expected,
            ),
        )
        .map_err(read_error)?;
        if tx.affected_rows() != 1 {
            return Err(HiveError::new(
                ErrorCode::StaleRevision,
                "The Task revision changed.",
            ));
        }
        tx.exec_drop(
            "INSERT INTO issue_updates (id, issue_id, kind, body, author_ref, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
            (
                &result.note_id,
                &args.issue,
                &args.kind,
                &request.body,
                &args.actor,
                sql_time,
            ),
        )
        .map_err(read_error)?;

        Ok(StagedMutation {
            record_id: args.issue.clone(),
            result: writes::encode(&result, Kind::Note)?,
        })
    }
}
