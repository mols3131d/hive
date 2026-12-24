use std::path::Path;

use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use crate::cli::{ArtifactCreateArgs, CommonOptions, WriteReview};
use crate::dolt::{
    DoltSuccess, DoltTarget, Snapshot,
    context_resolve::observe_time,
    is_uuid, is_uuid_v7, read_error,
    receipt_history::{HistoricalReceipt, valid_sha256, verify_delta},
    records::is_artifact_kind,
    scope::{require_active_area, require_active_area_at},
    workflow,
    writes::{
        self, Kind, Mutation, Proof, StagedMutation, TextInput, VerifiedReceipt, WriteIdentity,
        digest, invalid, new_uuid_v7, valid_revision, valid_title,
    },
};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain};

use super::{
    MAX_BODY_BYTES, ScopeKind,
    writes::{read_body, verify_links},
};

pub(in crate::dolt) const KIND: &str = "artifact.create";
const ARCHIVED: &str = "Artifact linking requires active Area ancestry.";
// Existing request-bound evidence uses version 1. Version 2 is reserved for a
// historical snapshot of a resolved delegation and is never accepted as input.
const DELEGATED_SNAPSHOT: u8 = 2;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateResult {
    version: u8,
    artifact_id: String,
    artifact_revision: String,
    area_id: Option<String>,
    area_revision: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    bot_id: Option<String>,
    area_id: Option<String>,
    expected_area_revision: Option<String>,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelegationReference {
    version: u8,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CurrentDelegation {
    version: u8,
    operation: String,
    workspace_id: String,
    actor_ref: String,
    area_id: String,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

fn read_delegation<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, HiveError> {
    writes::read_workflow_object(path).map_err(|_| workflow::unverified())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateScope {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    area_id: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    expected_area_revision: Option<String>,
}

type CreateProof = Proof<CreateEvidence, CreateScope>;

impl CreateProof {
    fn expected_revision(&self) -> Option<&str> {
        match self {
            Self::Reviewed(evidence) => evidence.expected_area_revision.as_deref(),
            Self::Routine { scope, .. } => scope.expected_area_revision.as_deref(),
        }
    }

    fn verifies(
        &self,
        selected: Scope<'_>,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        match self {
            Self::Reviewed(evidence) => selected.verifies(evidence, request, fingerprint, now),
            Self::Routine { routine, scope } => {
                scope.area_id.as_deref() == selected.area
                    && scope.expected_area_revision.as_deref() == selected.expected
                    && routine.verifies(
                        Kind::ArtifactCreate,
                        selected.workspace,
                        selected.actor,
                        request,
                        fingerprint,
                    )
            }
        }
    }
}

enum Authorization<'a> {
    Request(CreateProof),
    Delegated {
        reference: DelegationReference,
        source: &'a Path,
    },
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    workspace: &'a str,
    actor: &'a str,
    area: Option<&'a str>,
    expected: Option<&'a str>,
}

impl Scope<'_> {
    fn fingerprint(self, kind: &str, title: &str, body_sha256: &str) -> String {
        digest(
            json!([
                1,
                KIND,
                self.workspace,
                self.area,
                self.actor,
                self.expected,
                kind,
                title,
                body_sha256,
            ])
            .to_string()
            .as_bytes(),
        )
    }

    fn verifies(
        self,
        evidence: &CreateEvidence,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        evidence.operation == KIND
            && evidence.workspace_id == self.workspace
            && evidence.request_id == request
            && evidence.fingerprint == fingerprint
            && evidence.actor_ref == self.actor
            && evidence.area_id.as_deref() == self.area
            && evidence.expected_area_revision.as_deref() == self.expected
            && evidence.bot_id.is_none()
            && !evidence.withdrawn
            && [
                &evidence.authorization_ref,
                &evidence.evidence_id,
                &evidence.revision,
                &evidence.source_ref,
                &evidence.issuer_ref,
            ]
            .into_iter()
            .all(|value| workflow::valid_ref(value))
            && matches!((workflow::parse_time(&evidence.valid_from), workflow::parse_time(&evidence.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
    }
}

pub(in crate::dolt) struct Input<'a> {
    pub(in crate::dolt) area: Option<&'a str>,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) request_id: &'a str,
    pub(in crate::dolt) expected: Option<&'a str>,
    pub(in crate::dolt) body: TextInput<'a>,
    pub(in crate::dolt) kind: &'a str,
    pub(in crate::dolt) title: &'a str,
    pub(in crate::dolt) delegation_source: Option<&'a Path>,
}

struct Create<'a> {
    request_id: &'a str,
    kind: &'a str,
    title: &'a str,
    scope: Scope<'a>,
    body: &'a str,
    fingerprint: String,
    authorization: Authorization<'a>,
}

impl Create<'_> {
    fn resolve_delegation(
        &self,
        reference: &DelegationReference,
        source: &Path,
        now: OffsetDateTime,
    ) -> Result<CreateEvidence, HiveError> {
        let current: CurrentDelegation = read_delegation(source)?;
        if reference.version != 1
            || current.version != 1
            || current.authorization_ref != reference.authorization_ref
            || current.evidence_id != reference.evidence_id
            || current.revision != reference.revision
            || current.source_ref != reference.source_ref
        {
            return Err(workflow::unverified());
        }
        let evidence = CreateEvidence {
            version: DELEGATED_SNAPSHOT,
            operation: current.operation,
            workspace_id: current.workspace_id,
            request_id: self.request_id.to_owned(),
            fingerprint: self.fingerprint.clone(),
            actor_ref: current.actor_ref,
            bot_id: None,
            area_id: Some(current.area_id),
            expected_area_revision: self.scope.expected.map(str::to_owned),
            authorization_ref: current.authorization_ref,
            evidence_id: current.evidence_id,
            revision: current.revision,
            source_ref: current.source_ref,
            issuer_ref: current.issuer_ref,
            valid_from: current.valid_from,
            expires_at: current.expires_at,
            withdrawn: current.withdrawn,
        };
        if !self
            .scope
            .verifies(&evidence, self.request_id, &self.fingerprint, now)
        {
            return Err(workflow::unverified());
        }
        Ok(evidence)
    }
}

pub(super) fn write(
    common: &CommonOptions,
    args: &ArtifactCreateArgs,
) -> Result<DoltSuccess, HiveError> {
    let target = DoltTarget::parse(&args.target)?;
    let workspace = crate::workspace::config::read_explicit(
        common.workspace.as_deref().expect("validated workspace"),
    )?;
    write_resolved(&workspace, target.into(), args, args.area.as_deref())
}

pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    args: &ArtifactCreateArgs,
    area: Option<&str>,
) -> Result<DoltSuccess, HiveError> {
    if args.delegation_source.is_some() && area.is_none() {
        return Err(invalid("Artifact delegation requires a linked Area."));
    }
    let expected = match (area, args.if_match.as_deref()) {
        (None, None) => None,
        (Some(area), Some(value)) => {
            Some(writes::matched_revision(area, value).ok_or_else(invalid_link)?)
        }
        _ => return Err(invalid_link()),
    };
    Input {
        area,
        actor: &args.actor,
        request_id: &args.request_id,
        body: TextInput::File(&args.file),
        expected,
        kind: &args.kind,
        title: &args.title,
        delegation_source: args.delegation_source.as_deref(),
    }
    .write(workspace, target, &args.review)
}

fn invalid_link() -> HiveError {
    invalid(
        "For a direct link, supply an exact --area UUIDv7 and one --if-match AREA=REV. Standalone creation takes neither option.",
    )
}

impl Input<'_> {
    pub(in crate::dolt) fn write(
        self,
        workspace: &crate::workspace::config::Candidate,
        target: crate::workspace::runtime::RuntimeTarget<'_>,
        review: &WriteReview,
    ) -> Result<DoltSuccess, HiveError> {
        let area = self.area;
        let expected = match (area, self.expected) {
            (None, None) => None,
            (Some(id), Some(rev)) if is_uuid_v7(id) && valid_revision(rev) => Some(rev),
            _ => return Err(invalid_link()),
        };
        if !is_uuid(self.request_id) || !workflow::valid_ref(self.actor) {
            return Err(invalid("Supply a request UUID and an actor reference."));
        }
        if !is_artifact_kind(self.kind) || !valid_title(self.title) {
            return Err(invalid(
                "Supply a documented lowercase Artifact kind and a nonblank title of up to 255 characters without control characters.",
            ));
        }
        let body = self.body.read(read_body)?;
        let body = body.as_ref();
        if body.len() > MAX_BODY_BYTES as usize {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Artifact body exceeds 64 KiB.",
            ));
        }
        let scope = Scope {
            workspace: workspace.workspace_id(),
            actor: self.actor,
            area,
            expected,
        };
        let body_sha256 = digest(body.as_bytes());
        let fingerprint = scope.fingerprint(self.kind, self.title, &body_sha256);
        let execute = |fingerprint, authorization| {
            let create = Create {
                request_id: self.request_id,
                title: self.title,
                kind: self.kind,
                scope,
                fingerprint,
                body,
                authorization,
            };
            writes::execute(workspace, target, &create)
        };
        if let Some(source) = self.delegation_source {
            let path = review
                .evidence_file
                .as_deref()
                .ok_or_else(workflow::unverified)?;
            return execute(
                fingerprint,
                Authorization::Delegated {
                    reference: read_delegation(path)?,
                    source,
                },
            );
        }
        writes::review::Request {
            kind: Kind::ArtifactCreate,
            actor: self.actor,
            request_id: self.request_id,
            fingerprint,
            scope: json!({"area_id": area, "expected_area_revision": expected}),
            content: json!({"kind": self.kind, "title": self.title, "body_sha256": body_sha256}),
            effect: if area.is_some() {
                "Create one Artifact, link it directly to the Area and advance the Area revision."
            } else {
                "Create one standalone Artifact."
            },
        }
        .run_routine(workspace, target, review, |fingerprint, proof| {
            execute(fingerprint, Authorization::Request(proof))
        })
    }
}

impl Mutation for Create<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::ArtifactCreate,
            request_id: self.request_id,
            area_id: self.scope.area,
            record_id: None,
            actor: self.scope.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: match &self.authorization {
                Authorization::Request(proof) => proof.authorization_ref(|e| &e.authorization_ref),
                Authorization::Delegated { reference, .. } => &reference.authorization_ref,
            },
        }
    }

    fn routine(&self) -> Option<&writes::Routine> {
        match &self.authorization {
            Authorization::Request(proof) => proof.routine(),
            Authorization::Delegated { .. } => None,
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        // Delegated requests are checked only at the locked write or replay boundary.
        let Authorization::Request(proof) = &self.authorization else {
            return Ok(());
        };
        if matches!(proof, Proof::Reviewed(evidence) if evidence.version != 1)
            || !proof.verifies(self.scope, self.request_id, &self.fingerprint, now)
        {
            return Err(workflow::unverified());
        }
        Ok(())
    }

    fn evidence(&self) -> Result<String, HiveError> {
        let Authorization::Request(proof) = &self.authorization else {
            return Err(workflow::unverified());
        };
        writes::encode(proof, Kind::ArtifactCreate)
    }

    fn write_evidence(&self, now: OffsetDateTime) -> Result<String, HiveError> {
        match &self.authorization {
            Authorization::Request(_) => {
                self.verify_decision(now)?;
                self.evidence()
            }
            Authorization::Delegated { reference, source } => {
                let evidence = self.resolve_delegation(reference, source, now)?;
                writes::encode(&evidence, Kind::ArtifactCreate)
            }
        }
    }

    fn verify_locked_authorization(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        match &self.authorization {
            Authorization::Request(_) => self.verify_decision(now),
            Authorization::Delegated { reference, source } => {
                self.resolve_delegation(reference, source, now).map(|_| ())
            }
        }
    }

    fn verify_commit_delegation(&self, staged_evidence: &str) -> Result<(), HiveError> {
        let Authorization::Delegated { reference, source } = &self.authorization else {
            return Ok(());
        };
        let now = observe_time()?;
        let current = self.resolve_delegation(reference, source, now)?;
        if writes::encode(&current, Kind::ArtifactCreate)? != staged_evidence {
            return Err(workflow::unverified());
        }
        Ok(())
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        if let Some(area) = self.scope.area {
            super::Scope {
                kind: ScopeKind::Area,
                id: area,
            }
            .verify(snapshot)?;
        }
        Ok(())
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        if let (Some(area), Some(expected)) = (self.scope.area, self.scope.expected) {
            require_active_area(db, area, ARCHIVED)?;
            let revision: Option<String> = db
                .exec_first(
                    "SELECT revision FROM areas WHERE CAST(id AS BINARY) = ?",
                    (area,),
                )
                .map_err(read_error)?;
            if revision.as_deref() != Some(expected) {
                return Err(stale());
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
        let artifact = new_uuid_v7(now)?;
        let revision = new_uuid_v7(now)?;
        db.exec_drop(
            "INSERT INTO artifacts (id, kind, title, body, author_ref, revision, created_at, substantive_updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (&artifact, self.kind, self.title, self.body, self.scope.actor, &revision, sql_time, sql_time),
        ).map_err(read_error)?;
        let area_revision = if let (Some(area), Some(expected)) =
            (self.scope.area, self.scope.expected)
        {
            let new_revision = new_uuid_v7(now)?;
            db.exec_drop(
                "UPDATE areas SET revision = ? WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
                (&new_revision, area, expected),
            ).map_err(read_error)?;
            if db.affected_rows() != 1 {
                return Err(stale());
            }
            db.exec_drop(
                "INSERT INTO artifact_areas (artifact_id, area_id) VALUES (?, ?)",
                (&artifact, area),
            )
            .map_err(read_error)?;
            Some(new_revision)
        } else {
            None
        };
        let result = CreateResult {
            version: 1,
            artifact_id: artifact.clone(),
            artifact_revision: revision,
            area_id: self.scope.area.map(str::to_owned),
            area_revision,
        };
        Ok(StagedMutation {
            record_id: artifact,
            result: writes::encode(&result, Kind::ArtifactCreate)?,
        })
    }
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The selected Area revision changed.",
    )
}

pub(in crate::dolt) struct ScopedCreate {
    result: CreateResult,
    expected: Option<String>,
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    area: Option<&str>,
    artifact: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedCreate, HiveError> {
    if receipt.kind != KIND || receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result: CreateResult = receipt.decode_result()?;
    let proof: CreateProof = receipt.decode_evidence()?;
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor,
        area,
        expected: proof.expected_revision(),
    };
    let valid_area = match (area, scope.expected, result.area_revision.as_deref()) {
        (None, None, None) => true,
        (Some(id), Some(before), Some(after)) => {
            is_uuid_v7(id) && valid_revision(before) && is_uuid_v7(after) && before != after
        }
        _ => false,
    };
    let valid_evidence_version = match &proof {
        Proof::Reviewed(evidence) => {
            evidence.version == 1 || (evidence.version == DELEGATED_SNAPSHOT && area.is_some())
        }
        Proof::Routine { .. } => true,
    };
    if !valid_evidence_version
        || result.version != 1
        || result.area_id.as_deref() != area
        || artifact.is_some_and(|id| id != result.artifact_id)
        || !is_uuid_v7(&result.artifact_id)
        || !is_uuid_v7(&result.artifact_revision)
        || !valid_area
        || proof.authorization_ref(|e| &e.authorization_ref) != receipt.authorization_ref
        || !workflow::parse_time(&receipt.created_at)
            .is_some_and(|created| proof.verifies(scope, request, &receipt.fingerprint, created))
    {
        return Err(pending_commit_uncertain());
    }
    Ok(ScopedCreate {
        result,
        expected: proof.expected_revision().map(str::to_owned),
    })
}

pub(in crate::dolt) fn check_current_scope(
    snapshot: &mut Snapshot,
    scoped: &ScopedCreate,
) -> Result<(), HiveError> {
    let result = &scoped.result;
    let ids: Vec<String> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT id FROM artifacts AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 1"
            )
        },
        (&result.artifact_id,),
    )?;
    if ids.is_empty() {
        return Err(workflow::unverified());
    }
    let head = snapshot.commit.clone();
    verify_links(
        snapshot,
        &head,
        &result.artifact_id,
        result.area_id.as_deref(),
    )
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    scoped: &ScopedCreate,
) -> Result<VerifiedReceipt, HiveError> {
    // Receipt history validates both commit literals before this verifier runs.
    let base = &receipt.base_commit;
    let result = &scoped.result;
    let prior: Vec<String> = snapshot.exec_rows(
        |_| format!("SELECT id FROM artifacts AS OF '{base}' WHERE id = CAST(? AS CHAR) LIMIT 1"),
        (&result.artifact_id,),
    )?;
    let rows: Vec<(String, String, String, String, bool, String)> = snapshot.exec_rows(
        |_| format!(
            "SELECT kind, title, revision, author_ref,
                (created_at = substantive_updated_at AND DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ') = ?
                 AND source_ref IS NULL AND archived_at IS NULL AND archive_reason IS NULL),
                CASE WHEN OCTET_LENGTH(body) <= ? THEN LOWER(SHA2(CAST(body AS BINARY), 256)) ELSE '' END
             FROM artifacts AS OF '{introduced}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
        ),
        (&receipt.created_at, MAX_BODY_BYTES, &result.artifact_id),
    )?;
    let [(kind, title, revision, author, true, body_sha256)] = rows.as_slice() else {
        return Err(workflow::unverified());
    };
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor: &receipt.actor_ref,
        area: result.area_id.as_deref(),
        expected: scoped.expected.as_deref(),
    };
    if !prior.is_empty()
        || revision != &result.artifact_revision
        || author != &receipt.actor_ref
        || !is_artifact_kind(kind)
        || !valid_title(title)
        || !valid_sha256(body_sha256)
        || scope.fingerprint(kind, title, body_sha256) != receipt.fingerprint
    {
        return Err(workflow::unverified());
    }
    verify_links(snapshot, base, &result.artifact_id, None)?;
    verify_links(
        snapshot,
        introduced,
        &result.artifact_id,
        result.area_id.as_deref(),
    )?;
    if let (Some(area), Some(expected), Some(revision)) = (
        result.area_id.as_deref(),
        scoped.expected.as_deref(),
        result.area_revision.as_deref(),
    ) {
        require_active_area_at(&mut snapshot.connection, area, base, ARCHIVED)?;
        verify_area_revision(snapshot, base, introduced, area, expected, revision)?;
    }
    let mut expected = vec![("artifacts", 1, 0, 0), ("operation_receipts", 1, 0, 0)];
    if result.area_id.is_some() {
        expected.splice(0..0, [("areas", 0, 0, 1), ("artifact_areas", 1, 0, 0)]);
    }
    verify_delta(&mut snapshot.connection, base, introduced, &expected)?;
    Ok(VerifiedReceipt {
        result: json!(result),
        scope: json!({"area_id": result.area_id, "artifact_id": result.artifact_id}),
    })
}

pub(super) fn verify_area_revision(
    snapshot: &mut Snapshot,
    base: &str,
    introduced: &str,
    area: &str,
    expected: &str,
    revision: &str,
) -> Result<(), HiveError> {
    let unchanged: Vec<bool> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT (CAST(b.revision AS BINARY) = ? AND CAST(a.revision AS BINARY) = ?
                AND (CAST(b.parent_id AS BINARY) <=> CAST(a.parent_id AS BINARY))
                AND CAST(b.slug AS BINARY) = CAST(a.slug AS BINARY)
                AND CAST(b.name AS BINARY) = CAST(a.name AS BINARY)
                AND (CAST(b.description AS BINARY) <=> CAST(a.description AS BINARY))
                AND b.archived_at IS NULL AND a.archived_at IS NULL)
             FROM areas AS OF '{base}' b JOIN areas AS OF '{introduced}' a
               ON CAST(b.id AS BINARY) = CAST(a.id AS BINARY)
             WHERE CAST(b.id AS BINARY) = ? LIMIT 2"
            )
        },
        (expected, revision, area),
    )?;
    if unchanged != [true] {
        return Err(workflow::unverified());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn routine_creation_binds_area_revision_and_cannot_be_supplied_as_a_decision() {
        let selected = Scope {
            workspace: "01900000-0000-7000-8000-000000000001",
            actor: "fixture-actor",
            area: Some("01900000-0000-7000-8000-000000000002"),
            expected: Some("area-r1"),
        };
        let request = "01900000-0000-7000-8000-000000000003";
        let fingerprint = selected.fingerprint("report", "Fixture", &digest(b"body"));
        let proof = CreateProof::Routine {
            routine: writes::Routine::new(
                crate::cli::AgentRole::Queen,
                Kind::ArtifactCreate,
                selected.workspace,
                selected.actor,
                request,
                &fingerprint,
            ),
            scope: CreateScope {
                area_id: selected.area.map(str::to_owned),
                expected_area_revision: selected.expected.map(str::to_owned),
            },
        };
        let encoded = writes::encode(&proof, Kind::ArtifactCreate).unwrap();
        let decoded: CreateProof = serde_json::from_str(&encoded).unwrap();
        let now = observe_time().unwrap();
        assert!(decoded.verifies(selected, request, &fingerprint, now));
        let stale = Scope {
            expected: Some("area-r2"),
            ..selected
        };
        assert!(!decoded.verifies(stale, request, &fingerprint, now));
        let decision = json!({"decision": "allow", "evidence": decoded});
        assert!(
            serde_json::from_str::<writes::Decision<CreateEvidence>>(&decision.to_string())
                .is_err()
        );
    }

    #[test]
    fn commit_delegation_requires_the_same_current_evidence_as_staging() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("current.json");
        let scope = Scope {
            workspace: "01900000-0000-7000-8000-000000000001",
            actor: "fixture-actor",
            area: Some("01900000-0000-7000-8000-000000000002"),
            expected: Some("area-r1"),
        };
        let request_id = "01900000-0000-7000-8000-000000000003";
        let kind = "report";
        let title = "Fixture";
        let reference = DelegationReference {
            version: 1,
            authorization_ref: "fixture-auth".into(),
            evidence_id: "fixture-evidence".into(),
            revision: "grant-r1".into(),
            source_ref: "fixture-source".into(),
        };
        let mut current = json!({
            "version": 1, "operation": KIND, "workspace_id": scope.workspace,
            "actor_ref": scope.actor, "area_id": scope.area,
            "authorization_ref": reference.authorization_ref, "evidence_id": reference.evidence_id,
            "revision": reference.revision, "source_ref": reference.source_ref,
            "issuer_ref": "fixture-issuer", "valid_from": "2000-01-01T00:00:00Z",
            "expires_at": "2099-01-01T00:00:00Z", "withdrawn": false,
        });
        let publish = |value: &Value| std::fs::write(&source, value.to_string()).unwrap();
        publish(&current);
        let create = Create {
            request_id,
            kind,
            title,
            scope,
            body: "",
            fingerprint: scope.fingerprint(kind, title, &digest(b"")),
            authorization: Authorization::Delegated {
                reference,
                source: &source,
            },
        };
        let now = observe_time().unwrap();
        let staged = create.write_evidence(now).unwrap();
        let historical: CreateProof = serde_json::from_str(&staged).unwrap();
        assert!(historical.routine().is_none());
        assert!(historical.verifies(scope, request_id, &create.fingerprint, now));
        create.verify_commit_delegation(&staged).unwrap();

        current["issuer_ref"] = json!("fixture-replacement-issuer");
        publish(&current);
        assert!(create.verify_locked_authorization(now).is_ok());
        assert!(matches!(create.verify_commit_delegation(&staged),
            Err(error) if matches!(error.code, ErrorCode::AuthorityUnverified)));

        current["issuer_ref"] = json!("fixture-issuer");
        current["withdrawn"] = json!(true);
        publish(&current);
        assert!(matches!(create.verify_commit_delegation(&staged),
            Err(error) if matches!(error.code, ErrorCode::AuthorityUnverified)));
    }
}
