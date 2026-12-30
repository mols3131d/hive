//! Bounded Project planning over the shared owned-runtime writer.

pub(in crate::dolt) mod add_issue;
mod history;

use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use crate::cli::{CommonOptions, ProjectWrite, WriteReview};
use crate::dolt::{
    DoltSuccess, DoltTarget, PROJECT_SLUG_SCHEMA_VERSION, Snapshot, is_uuid, is_uuid_v7,
    read_error, valid_project_slug, workflow,
    writes::{
        self, Decision, Kind, Mutation, StagedMutation, WriteIdentity, digest, invalid,
        new_uuid_v7, valid_revision, valid_title,
    },
};
use crate::error::{ErrorCode, HiveError};

pub(in crate::dolt) use history::{ScopedProject, check_scope, verify_effect};

pub(in crate::dolt) const CREATE: &str = "project.create";
pub(in crate::dolt) const SET_SLUG: &str = "project.set-slug";
#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SlugAssignment {
    project_id: String,
    expected_project_revision: String,
    slug: String,
}

impl SlugAssignment {
    fn valid(&self) -> bool {
        is_uuid_v7(&self.project_id)
            && valid_revision(&self.expected_project_revision)
            && valid_project_slug(&self.slug)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Evidence<M> {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    #[serde(default, skip_serializing, rename = "bot_id")]
    _legacy_identity: (),
    membership: M,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slug_assignment: Option<SlugAssignment>,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

impl<M> Evidence<M> {
    fn verifies(
        &self,
        workspace: &str,
        actor: &str,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        self.version == 1
            && self.workspace_id == workspace
            && self.actor_ref == actor
            && self.request_id == request
            && self.fingerprint == fingerprint
            && !self.withdrawn
            && [
                &self.authorization_ref,
                &self.evidence_id,
                &self.revision,
                &self.source_ref,
                &self.issuer_ref,
            ]
            .into_iter()
            .all(|value| workflow::valid_ref(value))
            && matches!((workflow::parse_time(&self.valid_from), workflow::parse_time(&self.expires_at)),
                (Some(start), Some(end)) if start <= now && now < end)
    }
}

// Only stored receipts accept both formats. A caller-supplied decision must
// always decode as reviewed evidence and pass the existing validity checks.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Proof<M> {
    Reviewed(Box<Evidence<M>>),
    Routine(Routine<M>),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Routine<M> {
    version: u8,
    #[serde(flatten)]
    attribution: writes::Attribution,
    workspace_id: String,
    operation: String,
    actor_ref: String,
    request_id: String,
    fingerprint: String,
    #[serde(
        bound(deserialize = "M: Deserialize<'de>"),
        deserialize_with = "Deserialize::deserialize"
    )]
    membership: M,
}

impl<M> Proof<M> {
    fn reviewed(decision: Decision<Evidence<M>>) -> Result<Self, HiveError> {
        if decision.decision != "allow" {
            return Err(workflow::unverified());
        }
        Ok(Self::Reviewed(Box::new(decision.evidence)))
    }

    fn authorization_ref(&self) -> &str {
        match self {
            Self::Reviewed(evidence) => &evidence.authorization_ref,
            Self::Routine(routine) => routine.attribution.authorization_ref(),
        }
    }

    fn verifies(
        &self,
        kind: Kind,
        workspace: &str,
        actor: &str,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        match self {
            Self::Reviewed(evidence) => {
                evidence.operation == kind.name()
                    && evidence.verifies(workspace, actor, request, fingerprint, now)
            }
            Self::Routine(routine) => {
                matches!(kind, Kind::ProjectCreate | Kind::ProjectAddIssue)
                    && matches!(
                        (routine.version, routine.attribution),
                        (
                            2,
                            writes::Attribution::Role(
                                writes::LegacyRole::Queen | writes::LegacyRole::Operator
                            )
                        ) | (3, writes::Attribution::Caller(_))
                    )
                    && routine.workspace_id == workspace
                    && routine.operation == kind.name()
                    && routine.actor_ref == actor
                    && routine.request_id == request
                    && routine.fingerprint == fingerprint
            }
        }
    }

    fn membership(&self) -> &M {
        match self {
            Self::Reviewed(evidence) => &evidence.membership,
            Self::Routine(routine) => &routine.membership,
        }
    }

    fn slug_assignment(&self) -> Option<&SlugAssignment> {
        match self {
            Self::Reviewed(evidence) => evidence.slug_assignment.as_ref(),
            Self::Routine(_) => None,
        }
    }
}

fn plan<M: serde::de::DeserializeOwned>(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    review: &WriteReview,
    request: writes::review::Request<'_>,
    membership: M,
    execute: impl FnOnce(String, Proof<M>) -> Result<DoltSuccess, HiveError>,
) -> Result<DoltSuccess, HiveError> {
    if review.preview || review.evidence_file.is_some() || review.inline.decision.is_some() {
        return request.run(workspace, target, review, |fingerprint, decision| {
            execute(fingerprint, Proof::reviewed(decision)?)
        });
    }
    let routine = Routine {
        version: 3,
        attribution: writes::Attribution::Caller(review.caller),
        workspace_id: workspace.workspace_id().to_owned(),
        operation: request.kind.name().to_owned(),
        actor_ref: request.actor.to_owned(),
        request_id: request.request_id.to_owned(),
        fingerprint: request.fingerprint.clone(),
        membership,
    };
    execute(request.fingerprint, Proof::Routine(routine))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResultRow<M> {
    version: u8,
    project_id: String,
    project_revision: String,
    membership: M,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slug: Option<String>,
}

impl<M: Serialize> ResultRow<M> {
    fn stage(self, kind: Kind) -> Result<StagedMutation, HiveError> {
        Ok(StagedMutation {
            result: writes::encode(&self, kind)?,
            record_id: self.project_id,
        })
    }
}

pub(in crate::dolt) fn transfer_target(
    result: serde_json::Value,
) -> Result<(Option<String>, String), HiveError> {
    let row: ResultRow<Option<()>> =
        serde_json::from_value(result).map_err(|_| crate::error::pending_commit_uncertain())?;
    Ok((None, row.project_id))
}

enum Intent<'a> {
    Create(&'a str),
    SetSlug(SlugAssignment),
}

impl Intent<'_> {
    fn kind(&self) -> Kind {
        match self {
            Self::Create(_) => Kind::ProjectCreate,
            Self::SetSlug(_) => Kind::ProjectSetSlug,
        }
    }

    fn fingerprint(&self, workspace: &str, actor: &str) -> String {
        let payload = match self {
            Self::Create(name) => json!([1, CREATE, workspace, actor, name]),
            Self::SetSlug(assignment) => json!([
                1,
                SET_SLUG,
                workspace,
                actor,
                assignment.project_id,
                assignment.expected_project_revision,
                assignment.slug
            ]),
        };
        digest(payload.to_string().as_bytes())
    }

    fn slug_assignment(&self) -> Option<&SlugAssignment> {
        match self {
            Self::SetSlug(assignment) => Some(assignment),
            _ => None,
        }
    }
}

struct Planning<'a> {
    workspace: &'a str,
    actor: &'a str,
    request: &'a str,
    fingerprint: String,
    intent: Intent<'a>,
    proof: Proof<Option<()>>,
}

pub(super) fn write(
    common: &CommonOptions,
    command: &ProjectWrite,
) -> Result<DoltSuccess, HiveError> {
    let args = command.request();
    let target = DoltTarget::parse(&args.target)?;
    let workspace = crate::workspace::config::read_explicit(
        common.workspace.as_deref().expect("validated workspace"),
    )?;
    write_resolved(&workspace, target.into(), command)
}

pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    command: &ProjectWrite,
) -> Result<DoltSuccess, HiveError> {
    let args = command.request();
    if !is_uuid(&args.request_id) || !workflow::valid_ref(&args.actor) {
        return Err(invalid("Supply a request UUID and an actor reference."));
    }
    let workspace_id = workspace.workspace_id();
    let execute = |intent, fingerprint, proof| {
        let mutation = Planning {
            workspace: workspace_id,
            actor: &args.actor,
            request: &args.request_id,
            fingerprint,
            intent,
            proof,
        };
        writes::execute(workspace, target, &mutation)
    };
    match command {
        ProjectWrite::Create(create) => {
            if !valid_title(&create.name) {
                return Err(invalid(
                    "Supply a nonblank Project name of up to 255 characters without control characters.",
                ));
            }
            let intent = Intent::Create(&create.name);
            let request = writes::review::Request {
                kind: intent.kind(),
                actor: &args.actor,
                request_id: &args.request_id,
                fingerprint: intent.fingerprint(workspace_id, &args.actor),
                scope: json!({"membership": null}),
                content: json!({"name": create.name}),
                effect: "Create one active Project without a slug or Task membership.",
            };
            plan(
                workspace,
                target,
                &create.review,
                request,
                None,
                |fingerprint, proof| execute(intent, fingerprint, proof),
            )
        }
        ProjectWrite::AddIssue(args) => add_issue::write(workspace, target, args),
        ProjectWrite::SetSlug(args) => {
            let assignment = SlugAssignment {
                project_id: args.project_id.clone(),
                expected_project_revision: args.if_match.clone(),
                slug: args.slug.clone(),
            };
            if !assignment.valid() {
                return Err(invalid(
                    "Supply an exact Project UUIDv7, its expected revision UUIDv7, and a lowercase kebab-case slug of up to 100 characters.",
                ));
            }
            let intent = Intent::SetSlug(assignment);
            let fingerprint = intent.fingerprint(workspace_id, &args.request.actor);
            execute(
                intent,
                fingerprint,
                Proof::reviewed(writes::read_decision(&args.evidence_file)?)?,
            )
        }
    }
}

impl Mutation for Planning<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: self.intent.kind(),
            request_id: self.request,
            area_id: None,
            record_id: self
                .intent
                .slug_assignment()
                .map(|assignment| assignment.project_id.as_str()),
            actor: self.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self.proof.membership().is_none()
            && self.proof.slug_assignment() == self.intent.slug_assignment()
            && self.proof.verifies(
                self.intent.kind(),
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
        writes::encode(&self.proof, self.intent.kind())
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        if self.intent.slug_assignment().is_some()
            && snapshot.storage_schema_version < PROJECT_SLUG_SCHEMA_VERSION
        {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                "Project slug assignment requires storage schema 2. Stop the workspace and run hive workspace migrate-project-slugs.",
            ));
        }
        Ok(())
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        if let Some(assignment) = self.intent.slug_assignment() {
            return guard_slug_assignment(db, assignment);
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
        let project_revision = new_uuid_v7(now)?;
        let project_id = match &self.intent {
            Intent::Create(name) => {
                let project_id = new_uuid_v7(now)?;
                db.exec_drop(
                    "INSERT INTO projects (id, name, status, revision) VALUES (?, ?, 'active', ?)",
                    (&project_id, name, &project_revision),
                )
                .map_err(read_error)?;
                project_id
            }
            Intent::SetSlug(assignment) => {
                db.exec_drop(
                    "UPDATE projects SET slug = ?, revision = ?
                     WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ? AND slug IS NULL",
                    (
                        &assignment.slug, &project_revision, &assignment.project_id,
                        &assignment.expected_project_revision,
                    ),
                ).map_err(read_error)?;
                if db.affected_rows() != 1 {
                    return Err(stale());
                }
                assignment.project_id.clone()
            }
        };
        let result = ResultRow {
            version: 1,
            project_id,
            project_revision,
            membership: None::<()>,
            slug: self
                .intent
                .slug_assignment()
                .map(|assignment| assignment.slug.clone()),
        };
        result.stage(self.intent.kind())
    }
}

fn guard_slug_assignment(
    db: &mut Transaction<'_>,
    assignment: &SlugAssignment,
) -> Result<(), HiveError> {
    let project: Option<(String, Option<String>)> = db
        .exec_first(
            "SELECT revision, slug FROM projects WHERE CAST(id AS BINARY) = ?",
            (&assignment.project_id,),
        )
        .map_err(read_error)?;
    let Some((revision, existing)) = project else {
        return Err(HiveError::new(
            ErrorCode::NotFound,
            "The selected Project was not found.",
        ));
    };
    if revision != assignment.expected_project_revision {
        return Err(stale());
    }
    if existing.is_some() {
        return Err(HiveError::new(
            ErrorCode::AlreadyExists,
            "The Project already has a committed slug. Inspect it with hive project show or replay the original request.",
        ));
    }
    let taken: Option<u8> = db
        .exec_first(
            "SELECT 1 FROM projects WHERE slug = ? LIMIT 1",
            (&assignment.slug,),
        )
        .map_err(read_error)?;
    if taken.is_some() {
        return Err(HiveError::new(
            ErrorCode::AlreadyExists,
            "Another Project in this workspace already uses the requested slug.",
        ));
    }
    Ok(())
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The selected Project or Task revision changed.",
    )
}
