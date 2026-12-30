use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use crate::cli::{ArtifactUpdateArgs, CommonOptions, WriteReview};
use crate::dolt::{
    DoltSuccess, DoltTarget, Snapshot, is_uuid, is_uuid_v7, read_error,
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

pub(in crate::dolt) const KIND: &str = "artifact.update";
const ARCHIVED_AREA: &str = "Artifact updates require active Area ancestry.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateResult {
    version: u8,
    artifact_id: String,
    artifact_revision: String,
    area_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    #[serde(default, skip_serializing, rename = "bot_id")]
    _legacy_identity: (),
    area_id: Option<String>,
    artifact_id: String,
    expected_artifact_revision: String,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateScope {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    area_id: Option<String>,
    artifact_id: String,
    expected_artifact_revision: String,
}

type UpdateProof = Proof<UpdateEvidence, UpdateScope>;

impl UpdateProof {
    fn expected_revision(&self) -> &str {
        match self {
            Self::Reviewed(evidence) => &evidence.expected_artifact_revision,
            Self::Routine { scope, .. } => &scope.expected_artifact_revision,
        }
    }
}

struct Scope<'a> {
    workspace: &'a str,
    area: Option<&'a str>,
    artifact: &'a str,
    actor: &'a str,
    expected: &'a str,
}

impl Scope<'_> {
    fn fingerprint(&self, body_sha256: &str) -> String {
        digest(
            json!([
                1,
                KIND,
                self.workspace,
                self.area,
                self.artifact,
                self.actor,
                self.expected,
                body_sha256,
            ])
            .to_string()
            .as_bytes(),
        )
    }

    fn verifies(
        &self,
        proof: &UpdateProof,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        let evidence = match proof {
            Proof::Reviewed(evidence) => evidence,
            Proof::Routine { routine, scope } => {
                return scope.area_id.as_deref() == self.area
                    && scope.artifact_id == self.artifact
                    && scope.expected_artifact_revision == self.expected
                    && routine.verifies(
                        Kind::ArtifactUpdate,
                        self.workspace,
                        self.actor,
                        request,
                        fingerprint,
                    );
            }
        };
        evidence.version == 1
            && evidence.operation == KIND
            && evidence.workspace_id == self.workspace
            && evidence.request_id == request
            && evidence.fingerprint == fingerprint
            && evidence.actor_ref == self.actor
            && evidence.area_id.as_deref() == self.area
            && evidence.artifact_id == self.artifact
            && evidence.expected_artifact_revision == self.expected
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
    pub(in crate::dolt) artifact: &'a str,
}

struct Update<'a> {
    scope: Scope<'a>,
    request: &'a str,
    body: &'a str,
    fingerprint: String,
    proof: UpdateProof,
}

pub(super) fn write(
    common: &CommonOptions,
    args: &ArtifactUpdateArgs,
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
    args: &ArtifactUpdateArgs,
    area: Option<&str>,
) -> Result<DoltSuccess, HiveError> {
    Input {
        area,
        actor: &args.actor,
        request_id: &args.request_id,
        body: TextInput::File(&args.file),
        artifact: &args.id,
        expected: writes::matched_revision(&args.id, &args.if_match),
    }
    .write(workspace, target, &args.review)
}

impl Input<'_> {
    pub(in crate::dolt) fn write(
        self,
        workspace: &crate::workspace::config::Candidate,
        target: crate::workspace::runtime::RuntimeTarget<'_>,
        review: &WriteReview,
    ) -> Result<DoltSuccess, HiveError> {
        let area = self.area;
        if !is_uuid_v7(self.artifact) || area.is_some_and(|id| !is_uuid_v7(id)) {
            return Err(invalid(
                "Supply exact lowercase UUIDv7 Artifact and optional Area IDs.",
            ));
        }
        let expected = self
            .expected
            .filter(|revision| valid_revision(revision))
            .ok_or_else(|| invalid("Supply one exact --if-match ARTIFACT=REV."))?;
        if !is_uuid(self.request_id) || !workflow::valid_ref(self.actor) {
            return Err(invalid("Supply a request UUID and an actor reference."));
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
            area,
            artifact: self.artifact,
            actor: self.actor,
            expected,
        };
        let body_sha256 = digest(body.as_bytes());
        writes::review::Request {
            kind: Kind::ArtifactUpdate,
            actor: self.actor,
            request_id: self.request_id,
            fingerprint: scope.fingerprint(&body_sha256),
            scope: json!({
                "area_id": area, "artifact_id": self.artifact, "expected_artifact_revision": expected,
            }),
            content: json!({"body_sha256": body_sha256}),
            effect: "Replace the Artifact body and advance its revision without changing links.",
        }
        .run_routine(workspace, target, review, |fingerprint, proof| {
            let update = Update {
                fingerprint,
                scope,
                request: self.request_id,
                body,
                proof,
            };
            writes::execute(workspace, target, &update)
        })
    }
}

impl Mutation for Update<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::ArtifactUpdate,
            request_id: self.request,
            area_id: self.scope.area,
            record_id: Some(self.scope.artifact),
            actor: self.scope.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(|e| &e.authorization_ref),
        }
    }

    fn routine(&self) -> Option<&writes::Routine> {
        self.proof.routine()
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self
            .scope
            .verifies(&self.proof, self.request, &self.fingerprint, now)
        {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.proof, Kind::ArtifactUpdate)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let head = snapshot.commit.clone();
        verify_links(snapshot, &head, self.scope.artifact, self.scope.area)?;
        if let Some(area) = self.scope.area {
            super::Scope {
                kind: ScopeKind::Area,
                id: area,
            }
            .verify(snapshot)?;
        }
        let rows: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT id FROM artifacts AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
                )
            },
            (self.scope.artifact,),
        )?;
        if rows.len() != 1 {
            return Err(missing());
        }
        Ok(())
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        // The shared writer has verified this transaction starts at the same
        // clean base used by check_scope.
        if let Some(area) = self.scope.area {
            require_active_area(db, area, ARCHIVED_AREA)?;
        }
        let rows: Vec<(String, String, String, String, bool, bool, bool)> = db
            .exec(
                "SELECT kind, title, author_ref, revision, archived_at IS NOT NULL,
                        archive_reason IS NOT NULL, CAST(body AS BINARY) = CAST(? AS BINARY)
                 FROM artifacts WHERE CAST(id AS BINARY) = ? LIMIT 2",
                (self.body, self.scope.artifact),
            )
            .map_err(read_error)?;
        let [(kind, title, author, revision, archived, has_reason, same_body)] = rows.as_slice()
        else {
            return Err(missing());
        };
        if !valid_metadata(kind, title, author, revision) || archived != has_reason {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The selected Artifact is invalid.",
            ));
        }
        if *archived {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "An archived Artifact cannot be edited.",
            ));
        }
        if revision != self.scope.expected {
            return Err(stale());
        }
        if *same_body {
            return Err(HiveError::new(
                ErrorCode::InvalidTransition,
                "The supplied Markdown is identical to the current Artifact body.",
            ));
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
        let revision = new_uuid_v7(now)?;
        db.exec_drop(
            "UPDATE artifacts SET body = ?, revision = ?, substantive_updated_at = ?
             WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
            (
                self.body,
                &revision,
                sql_time,
                self.scope.artifact,
                self.scope.expected,
            ),
        )
        .map_err(read_error)?;
        if db.affected_rows() != 1 {
            return Err(stale());
        }

        let result = UpdateResult {
            version: 1,
            artifact_id: self.scope.artifact.to_owned(),
            artifact_revision: revision,
            area_id: self.scope.area.map(str::to_owned),
        };
        Ok(StagedMutation {
            record_id: result.artifact_id.clone(),
            result: writes::encode(&result, Kind::ArtifactUpdate)?,
        })
    }
}

fn valid_metadata(kind: &str, title: &str, author: &str, revision: &str) -> bool {
    is_artifact_kind(kind)
        && valid_title(title)
        && workflow::valid_ref(author)
        && valid_revision(revision)
}

fn missing() -> HiveError {
    HiveError::new(ErrorCode::NotFound, "The selected Artifact was not found.")
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The selected Artifact revision changed.",
    )
}

pub(in crate::dolt) struct ScopedUpdate {
    result: UpdateResult,
    expected: String,
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    area: Option<&str>,
    artifact: &str,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedUpdate, HiveError> {
    if receipt.kind != KIND || receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result: UpdateResult = receipt.decode_result()?;
    let proof: UpdateProof = receipt.decode_evidence()?;
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor,
        area,
        artifact,
        expected: proof.expected_revision(),
    };
    if result.version != 1
        || result.area_id.as_deref() != area
        || result.artifact_id != artifact
        || area.is_some_and(|area| !is_uuid_v7(area))
        || !is_uuid_v7(artifact)
        || !is_uuid_v7(&result.artifact_revision)
        || !valid_revision(scope.expected)
        || result.artifact_revision == scope.expected
        || proof.authorization_ref(|e| &e.authorization_ref) != receipt.authorization_ref
        || !workflow::parse_time(&receipt.created_at)
            .is_some_and(|created| scope.verifies(&proof, request, &receipt.fingerprint, created))
    {
        return Err(pending_commit_uncertain());
    }
    Ok(ScopedUpdate {
        result,
        expected: proof.expected_revision().to_owned(),
    })
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    scoped: &ScopedUpdate,
) -> Result<VerifiedReceipt, HiveError> {
    // The shared receipt history verifies the commit hashes and direct parent.
    let base = &receipt.base_commit;
    let result = &scoped.result;
    verify_links(
        snapshot,
        base,
        &result.artifact_id,
        result.area_id.as_deref(),
    )?;
    if let Some(area) = result.area_id.as_deref() {
        require_active_area_at(&mut snapshot.connection, area, base, ARCHIVED_AREA)?;
    }
    let rows: Vec<(String, String, String, bool, String)> = snapshot.exec_rows(
        |_| format!(
            "SELECT b.kind, b.title, b.author_ref,
                (CAST(b.revision AS BINARY) = ? AND CAST(a.revision AS BINARY) = ?
                 AND CAST(b.body AS BINARY) <> CAST(a.body AS BINARY)
                 AND CAST(b.kind AS BINARY) = CAST(a.kind AS BINARY)
                 AND CAST(b.title AS BINARY) = CAST(a.title AS BINARY)
                 AND CAST(b.author_ref AS BINARY) = CAST(a.author_ref AS BINARY)
                 AND (CAST(b.source_ref AS BINARY) <=> CAST(a.source_ref AS BINARY))
                 AND b.created_at = a.created_at
                 AND b.archived_at IS NULL AND a.archived_at IS NULL
                 AND b.archive_reason IS NULL AND a.archive_reason IS NULL
                 AND DATE_FORMAT(a.substantive_updated_at, '%Y-%m-%dT%H:%i:%s.%fZ') = ?),
                CASE WHEN OCTET_LENGTH(a.body) <= ? THEN LOWER(SHA2(CAST(a.body AS BINARY), 256)) ELSE '' END
             FROM artifacts AS OF '{base}' b JOIN artifacts AS OF '{introduced}' a
             ON CAST(b.id AS BINARY) = CAST(a.id AS BINARY)
             WHERE CAST(b.id AS BINARY) = ? LIMIT 2"
        ),
        (&scoped.expected, &result.artifact_revision, &receipt.created_at, MAX_BODY_BYTES, &result.artifact_id),
    )?;
    let [(kind, title, author, true, body_sha256)] = rows.as_slice() else {
        return Err(workflow::unverified());
    };
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        area: result.area_id.as_deref(),
        artifact: &result.artifact_id,
        actor: &receipt.actor_ref,
        expected: &scoped.expected,
    };
    if !valid_metadata(kind, title, author, scope.expected)
        || !valid_sha256(body_sha256)
        || scope.fingerprint(body_sha256) != receipt.fingerprint
    {
        return Err(workflow::unverified());
    }
    verify_delta(
        &mut snapshot.connection,
        base,
        introduced,
        &[("artifacts", 0, 0, 1), ("operation_receipts", 1, 0, 0)],
    )?;
    Ok(VerifiedReceipt {
        result: json!(result),
        scope: json!({"area_id": result.area_id, "artifact_id": result.artifact_id}),
    })
}
