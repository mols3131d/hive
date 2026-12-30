//! A single explicit Artifact link. The owner Area scopes an Issue link,
//! but does not become a second direct link.
mod history;

pub(in crate::dolt) use history::{Receipt, check_receipt};

use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use super::{MAX_BODY_BYTES, ScopeKind, named, writes::verify_direct};
use crate::cli::WriteReview;
use crate::dolt::{
    DoltSuccess, Snapshot, is_uuid, is_uuid_v7,
    issue::relation::{Endpoint, Issue},
    read_error,
    records::is_artifact_kind,
    scope::require_active_area,
    workflow,
    writes::{
        self, Kind, Mutation, Proof, StagedMutation, WriteIdentity, digest, invalid, new_uuid_v7,
        valid_revision, valid_title,
    },
};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config::Candidate;
use crate::workspace::runtime::RuntimeTarget;

const ARCHIVED: &str = "An Artifact link requires active Area ancestry.";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::dolt) enum Operation {
    #[serde(rename = "artifact.create-for-issue")]
    CreateForIssue,
    #[serde(rename = "artifact.link-issue")]
    LinkIssue,
    #[serde(rename = "artifact.link-area")]
    LinkArea,
    #[serde(rename = "artifact.update-for-issue")]
    UpdateForIssue,
}

impl Operation {
    pub(in crate::dolt) fn name(self) -> &'static str {
        match self {
            Self::CreateForIssue => "artifact.create-for-issue",
            Self::LinkIssue => "artifact.link-issue",
            Self::LinkArea => "artifact.link-area",
            Self::UpdateForIssue => "artifact.update-for-issue",
        }
    }

    pub(in crate::dolt) fn grants(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::CreateForIssue => &[
                ("artifacts", "INSERT"),
                ("issues", "UPDATE"),
                ("artifact_issues", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::LinkIssue => &[
                ("artifacts", "UPDATE"),
                ("issues", "UPDATE"),
                ("artifact_issues", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::LinkArea => &[
                ("artifacts", "UPDATE"),
                ("areas", "UPDATE"),
                ("artifact_areas", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::UpdateForIssue => &[("artifacts", "UPDATE"), ("operation_receipts", "INSERT")],
        }
    }
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Link {
    pub(in crate::dolt) area_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::dolt) document_index: Option<u16>,
    pub(in crate::dolt) issue_id: Option<String>,
    pub(in crate::dolt) expected_target_revision: Option<String>,
    pub(in crate::dolt) artifact_id: Option<String>,
    pub(in crate::dolt) expected_artifact_revision: Option<String>,
}

impl Link {
    fn operation(&self) -> Result<Operation, HiveError> {
        let invalid = || {
            invalid(
                "Supply the exact Artifact, Area and Task scope and incident revisions for this operation.",
            )
        };
        if !is_uuid_v7(&self.area_id)
            || self
                .issue_id
                .as_deref()
                .is_some_and(|id| !is_uuid_v7(id) || id == self.area_id)
            || self.artifact_id.as_deref().is_some_and(|id| {
                !is_uuid_v7(id) || id == self.area_id || self.issue_id.as_deref() == Some(id)
            })
            || (self.document_index.is_some() && self.artifact_id.is_some())
            || self.artifact_id.is_some() != self.expected_artifact_revision.is_some()
            || [
                &self.expected_target_revision,
                &self.expected_artifact_revision,
            ]
            .into_iter()
            .flatten()
            .any(|r| !valid_revision(r))
        {
            return Err(invalid());
        }
        match (
            self.artifact_id.is_some(),
            self.issue_id.is_some(),
            self.expected_target_revision.is_some(),
        ) {
            (false, true, true) => Ok(Operation::CreateForIssue),
            (true, true, true) => Ok(Operation::LinkIssue),
            (true, false, true) => Ok(Operation::LinkArea),
            (true, true, false) => Ok(Operation::UpdateForIssue),
            _ => Err(invalid()),
        }
    }

    fn endpoint(&self) -> Option<Endpoint> {
        Some(Endpoint {
            area_id: self.area_id.clone(),
            issue_id: self.issue_id.clone()?,
            expected_issue_revision: self.expected_target_revision.clone()?,
        })
    }

    fn target(&self) -> (ScopeKind, &str) {
        match self.issue_id.as_deref() {
            Some(id) => (ScopeKind::Issue, id),
            None => (ScopeKind::Area, &self.area_id),
        }
    }

    fn fingerprint(
        &self,
        workspace: &str,
        actor: &str,
        kind: &str,
        title: &str,
        hash: &str,
        name: Option<&str>,
    ) -> Result<String, HiveError> {
        let operation = self.operation()?;
        if self.document_index.is_some() != name.is_some() {
            return Err(invalid(
                "A named document needs both its name and schema position.",
            ));
        }
        let payload = json!([
            1,
            operation,
            workspace,
            actor,
            self.area_id,
            self.issue_id,
            self.expected_target_revision,
            self.artifact_id,
            self.expected_artifact_revision,
            kind,
            title,
            hash
        ]);
        // Preserve the old fingerprint byte for byte for ordinary links.
        let payload = match name {
            Some(name) => json!(["task-document", payload, self.document_index, name]),
            None => payload,
        };
        Ok(digest(payload.to_string().as_bytes()))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    version: u8,
    operation: Operation,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    #[serde(default, skip_serializing, rename = "bot_id")]
    _legacy_identity: (),
    link: Link,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

impl Evidence {
    fn verify(
        &self,
        workspace: &str,
        request: &str,
        actor: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        if self.version == 1
            && self.workspace_id == workspace
            && self.request_id == request
            && self.actor_ref == actor
            && self.fingerprint == fingerprint
            && self.link.operation().ok() == Some(self.operation)
            && !self.withdrawn
            && [
                &self.authorization_ref,
                &self.evidence_id,
                &self.revision,
                &self.source_ref,
                &self.issuer_ref,
            ]
            .into_iter()
            .all(|v| workflow::valid_ref(v))
            && matches!((workflow::parse_time(&self.valid_from), workflow::parse_time(&self.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
        {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LinkScope {
    link: Link,
}

type LinkProof = Proof<Evidence, LinkScope>;

impl LinkProof {
    fn link(&self) -> &Link {
        match self {
            Self::Reviewed(evidence) => &evidence.link,
            Self::Routine { scope, .. } => &scope.link,
        }
    }

    fn verify(
        &self,
        operation: Operation,
        workspace: &str,
        request: &str,
        actor: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> Result<(), HiveError> {
        match self {
            Self::Reviewed(evidence) if evidence.operation == operation => {
                evidence.verify(workspace, request, actor, fingerprint, now)
            }
            // Derive the operation from the endpoints before checking routine authority.
            // A body edit never carries an Issue revision or inserts a new Issue link.
            Self::Routine { routine, scope }
                if scope.link.operation().ok() == Some(operation)
                    && routine.verifies(
                        Kind::Linked(operation),
                        workspace,
                        actor,
                        request,
                        fingerprint,
                    ) =>
            {
                Ok(())
            }
            _ => Err(workflow::unverified()),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResultRow {
    version: u8,
    artifact_id: String,
    artifact_revision: String,
    area_id: String,
    issue_id: Option<String>,
    target_revision: Option<String>,
}

pub(in crate::dolt) struct Input<'a> {
    pub(in crate::dolt) link: Link,
    pub(in crate::dolt) name: Option<&'a str>,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) request: &'a str,
    pub(in crate::dolt) kind: &'a str,
    pub(in crate::dolt) title: &'a str,
    pub(in crate::dolt) body: &'a str,
}

impl Input<'_> {
    pub(in crate::dolt) fn write(
        self,
        workspace: &Candidate,
        target: RuntimeTarget<'_>,
        review: &WriteReview,
    ) -> Result<DoltSuccess, HiveError> {
        if !is_artifact_kind(self.kind)
            || !valid_title(self.title)
            || !is_uuid(self.request)
            || !workflow::valid_ref(self.actor)
        {
            return Err(invalid(
                "Supply a valid Artifact kind, title, actor and request UUID.",
            ));
        }
        if self.body.len() > MAX_BODY_BYTES as usize {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Artifact body exceeds 64 KiB.",
            ));
        }
        let operation = self.link.operation()?;
        let hash = digest(self.body.as_bytes());
        let id = workspace.workspace_id();
        let mut content = json!({"kind":self.kind,"title":self.title,"body_sha256":hash});
        if let Some(name) = self.name {
            content["name"] = json!(name);
        }
        writes::review::Request {
            kind: Kind::Linked(operation),
            actor: self.actor,
            request_id: self.request,
            fingerprint: self.link.fingerprint(id, self.actor, self.kind, self.title, &hash, self.name)?,
            scope: json!({"link": self.link}),
            content,
            effect: match operation {
                Operation::CreateForIssue if self.name.is_some() => "Create and bind the named Markdown Artifact and advance the Task revision.",
                Operation::CreateForIssue => "Create one Artifact, link it to the Task and advance the Task revision.",
                Operation::LinkArea | Operation::LinkIssue => "Save the standalone Artifact body, add one direct link and advance both revisions.",
                Operation::UpdateForIssue => "Replace the Task-linked Artifact body and advance only the Artifact revision.",
            },
        }
        .run_routine(workspace, target, review, |fingerprint, proof| {
            let save = Save { input: self, workspace: id, operation, fingerprint, proof };
            writes::execute(workspace, target, &save)
        })
    }
}

struct Save<'a> {
    input: Input<'a>,
    workspace: &'a str,
    operation: Operation,
    fingerprint: String,
    proof: LinkProof,
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The Artifact or link target revision changed.",
    )
}

impl Mutation for Save<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::Linked(self.operation),
            request_id: self.input.request,
            area_id: Some(&self.input.link.area_id),
            record_id: self.input.link.artifact_id.as_deref(),
            actor: self.input.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(|e| &e.authorization_ref),
        }
    }

    fn routine(&self) -> Option<&writes::Routine> {
        self.proof.routine()
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self.proof.link() != &self.input.link {
            return Err(workflow::unverified());
        }
        self.proof.verify(
            self.operation,
            self.workspace,
            self.input.request,
            self.input.actor,
            &self.fingerprint,
            now,
        )
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.proof, Kind::Linked(self.operation))
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        self.input.link.check_scope(snapshot)
    }

    fn guard(&self, db: &mut Transaction<'_>, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let link = &self.input.link;
        require_active_area(db, &link.area_id, ARCHIVED)?;
        if let Some(endpoint) = link.endpoint() {
            let issue = Issue::read(db, &endpoint, None)?;
            issue.validate_state(db, &endpoint, None)?;
            if let Some(name) = self.input.name {
                let index = named::select(snapshot, &endpoint.issue_id, name)?;
                if Some(index) != link.document_index {
                    return Err(workflow::unverified());
                }
            }
            if issue.revision != endpoint.expected_issue_revision {
                return Err(stale());
            }
        }
        if let Some(id) = &link.artifact_id {
            let base = snapshot.commit.clone();
            let before = history::Artifact::read(snapshot, &base, id)?
                .ok_or_else(|| HiveError::new(ErrorCode::NotFound, "Artifact not found."))?;
            if Some(&before.revision) != link.expected_artifact_revision.as_ref() {
                return Err(stale());
            }
            if before.kind != self.input.kind || before.title != self.input.title {
                return Err(invalid(
                    "Artifact edits must retain the original kind and title.",
                ));
            }
            let existing = self.operation == Operation::UpdateForIssue;
            verify_direct(snapshot, &base, id, existing.then(|| link.target()))?;
            if existing && before.hash == digest(self.input.body.as_bytes()) {
                return Err(invalid("The Artifact edit would make no change."));
            }
        }
        Ok(())
    }

    fn stage(
        &self,
        db: &mut Transaction<'_>,
        (): (),
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError> {
        let data = &self.input;
        let link = &data.link;
        let revision = new_uuid_v7(now)?;
        let artifact = if let Some(id) = &link.artifact_id {
            db.exec_drop(
                "UPDATE artifacts SET body = ?, revision = ?, substantive_updated_at = ?
                WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
                (
                    data.body,
                    &revision,
                    sql_time,
                    id,
                    &link.expected_artifact_revision,
                ),
            )
            .map_err(read_error)?;
            if db.affected_rows() != 1 {
                return Err(stale());
            }
            id.clone()
        } else {
            let id = new_uuid_v7(now)?;
            db.exec_drop("INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                (&id, data.kind, data.title, data.body, data.actor, &revision, sql_time, sql_time),
            ).map_err(read_error)?;
            id
        };
        let target_revision = if let Some(expected) = &link.expected_target_revision {
            let (kind, id) = link.target();
            let (table, join, column) = kind.tables();
            let next = new_uuid_v7(now)?;
            db.exec_drop(format!("UPDATE {table} SET revision = ? WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?"),
                (&next, id, expected),
            ).map_err(read_error)?;
            if db.affected_rows() != 1 {
                return Err(stale());
            }
            db.exec_drop(
                format!("INSERT INTO {join} (artifact_id, {column}) VALUES (?, ?)"),
                (&artifact, id),
            )
            .map_err(read_error)?;
            if let Some(index) = link.document_index {
                db.exec_drop(
                    "INSERT INTO task_artifacts (issue_id, document_index, artifact_id) VALUES (?, ?, ?)",
                    (id, index, &artifact),
                ).map_err(read_error)?;
            }
            Some(next)
        } else {
            None
        };
        let result = ResultRow {
            version: 1,
            artifact_id: artifact.clone(),
            artifact_revision: revision,
            area_id: link.area_id.clone(),
            issue_id: link.issue_id.clone(),
            target_revision,
        };
        Ok(StagedMutation {
            record_id: artifact,
            result: writes::encode(&result, Kind::Linked(self.operation))?,
        })
    }
}

impl Link {
    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        super::Scope {
            kind: ScopeKind::Area,
            id: &self.area_id,
        }
        .verify(snapshot)?;
        if let Some(id) = &self.issue_id {
            let issue = crate::dolt::issue::SelectedIssue::read(snapshot, id)?;
            if issue.area_id() != self.area_id {
                return Err(workflow::unverified());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_drone_receipts_cannot_add_an_issue_link() {
        let workspace = "01900000-0000-7000-8000-000000000001";
        let request = "01900000-0000-7000-8000-000000000002";
        let actor = "fixture-actor";
        let fingerprint = digest(b"request");
        let check = |role, operation, target| {
            let mut proof = LinkProof::Routine {
                routine: writes::Routine::new(
                    Kind::Linked(operation),
                    workspace,
                    actor,
                    request,
                    &fingerprint,
                ),
                scope: LinkScope {
                    link: Link {
                        area_id: "01900000-0000-7000-8000-000000000003".into(),
                        issue_id: Some("01900000-0000-7000-8000-000000000004".into()),
                        artifact_id: Some("01900000-0000-7000-8000-000000000005".into()),
                        expected_artifact_revision: Some("artifact-r1".into()),
                        document_index: None,
                        expected_target_revision: target,
                    },
                },
            };
            if let LinkProof::Routine { routine, .. } = &mut proof {
                routine.version = 2;
                routine.attribution = writes::Attribution::Role(role);
            }
            let encoded = writes::encode(&proof, Kind::Linked(operation)).unwrap();
            let decoded: LinkProof = serde_json::from_str(&encoded).unwrap();
            decoded.verify(
                operation,
                workspace,
                request,
                actor,
                &fingerprint,
                OffsetDateTime::UNIX_EPOCH,
            )
        };
        let revision = Some(String::from("issue-r1"));
        assert!(check(writes::LegacyRole::Drone, Operation::UpdateForIssue, None).is_ok());
        assert!(
            check(
                writes::LegacyRole::Drone,
                Operation::UpdateForIssue,
                revision.clone()
            )
            .is_err()
        );
        assert!(
            check(
                writes::LegacyRole::Drone,
                Operation::LinkIssue,
                revision.clone()
            )
            .is_err()
        );
        assert!(check(writes::LegacyRole::Overlord, Operation::LinkIssue, revision).is_ok());
    }
}
