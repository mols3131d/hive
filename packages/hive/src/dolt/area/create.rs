use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use crate::cli::{AreaCreateArgs, Caller, CommonOptions, is_slug};
use crate::dolt::{
    DoltSuccess, DoltTarget, Snapshot, is_uuid, is_uuid_v7, read_error,
    receipt_history::{HistoricalReceipt, verify_delta},
    scope::{require_active_area, require_active_area_at},
    workflow,
    writes::{
        self, Kind, Mutation, StagedMutation, VerifiedReceipt, WriteIdentity, digest, invalid,
        new_uuid_v7, valid_revision, valid_title,
    },
};
use crate::error::{ErrorCode, HiveError};

pub(in crate::dolt) const KIND: &str = "area.create";
const ARCHIVED: &str = "Area creation requires active parent ancestry.";
const SLUG_SCOPE: &str = "parent_id <=> CAST(? AS CHAR) AND slug = CAST(? AS CHAR)";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateEvidence {
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    #[serde(default, skip_serializing, rename = "bot_id")]
    _legacy_identity: (),
    // Both keys must be present, including explicit nulls for a workspace-level decision.
    #[serde(deserialize_with = "Option::deserialize")]
    parent_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    expected_parent_revision: Option<String>,
    authorization_ref: String,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

// Original operator receipts have neither key. A present key must have
// a known value, so malformed attribution cannot fall back to the operator.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DirectCreate {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    role: Option<writes::LegacyRole>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    caller: Option<Caller>,
    version: u8,
    operation: String,
    workspace_id: String,
    request_id: String,
    fingerprint: String,
    actor_ref: String,
    parent_id: Option<String>,
    expected_parent_revision: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum CreateProof {
    Reviewed(Box<CreateEvidence>),
    Direct(DirectCreate),
}

impl CreateProof {
    fn authorization_ref(&self) -> &str {
        match self {
            Self::Reviewed(evidence) => &evidence.authorization_ref,
            Self::Direct(proof) => match (proof.caller, proof.role) {
                (Some(caller), _) => writes::Attribution::Caller(caller).authorization_ref(),
                (_, Some(role)) => writes::Attribution::Role(role).authorization_ref(),
                _ => "routine:operator",
            },
        }
    }

    fn expected_parent_revision(&self) -> Option<&str> {
        match self {
            Self::Reviewed(evidence) => evidence.expected_parent_revision.as_deref(),
            Self::Direct(evidence) => evidence.expected_parent_revision.as_deref(),
        }
    }

    fn verifies(
        &self,
        scope: Scope<'_>,
        request: &str,
        fingerprint: &str,
        now: OffsetDateTime,
    ) -> bool {
        match self {
            Self::Reviewed(evidence) => scope.verifies(evidence, request, fingerprint, now),
            Self::Direct(evidence) => {
                let (parent, revision) = scope.parent.unzip();
                matches!(
                    (evidence.version, evidence.caller, evidence.role),
                    (2, None, None | Some(writes::LegacyRole::Queen)) | (3, Some(_), None)
                ) && evidence.operation == KIND
                    && evidence.workspace_id == scope.workspace
                    && evidence.actor_ref == scope.actor
                    && evidence.request_id == request
                    && evidence.fingerprint == fingerprint
                    && evidence.parent_id.as_deref() == parent
                    && evidence.expected_parent_revision.as_deref() == revision
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateResult {
    version: u8,
    area_id: String,
    area_revision: String,
    #[serde(deserialize_with = "Option::deserialize")]
    parent_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    parent_revision: Option<String>,
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    workspace: &'a str,
    actor: &'a str,
    parent: Option<(&'a str, &'a str)>,
}

impl Scope<'_> {
    fn fingerprint(self, slug: &str, name: &str) -> String {
        let (parent, expected) = self.parent.unzip();
        digest(
            json!([
                1,
                KIND,
                self.workspace,
                parent,
                self.actor,
                expected,
                slug,
                name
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
        let (parent, expected) = self.parent.unzip();
        evidence.version == 1
            && evidence.operation == KIND
            && evidence.workspace_id == self.workspace
            && evidence.request_id == request
            && evidence.fingerprint == fingerprint
            && evidence.actor_ref == self.actor
            && evidence.parent_id.as_deref() == parent
            && evidence.expected_parent_revision.as_deref() == expected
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

struct Create<'a> {
    args: &'a AreaCreateArgs,
    scope: Scope<'a>,
    fingerprint: String,
    proof: CreateProof,
}

pub(super) fn write(
    common: &CommonOptions,
    args: &AreaCreateArgs,
) -> Result<DoltSuccess, HiveError> {
    let target = DoltTarget::parse(&args.target)?;
    let workspace = crate::workspace::config::read_explicit(
        common.workspace.as_deref().expect("validated workspace"),
    )?;
    write_resolved(&workspace, target.into(), args)
}

pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    args: &AreaCreateArgs,
) -> Result<DoltSuccess, HiveError> {
    let parent = match (args.parent.as_deref(), args.if_match.as_deref()) {
        (None, None) => None,
        (Some(parent), Some(expected)) if is_uuid_v7(parent) => Some((
            parent,
            expected
                .split_once('=')
                .filter(|(id, rev)| *id == parent && valid_revision(rev))
                .map(|(_, rev)| rev)
                .ok_or_else(invalid_parent)?,
        )),
        _ => return Err(invalid_parent()),
    };
    if !is_uuid(&args.request_id) || !workflow::valid_ref(&args.actor) {
        return Err(invalid(
            "Supply a canonical request UUID and an explicit actor reference.",
        ));
    }
    if !valid_slug(&args.slug) || !valid_title(&args.name) {
        return Err(invalid(
            "Supply a lowercase kebab-case Area slug of up to 100 bytes and a nonblank name of up to 255 characters without control characters.",
        ));
    }
    let scope = Scope {
        workspace: workspace.workspace_id(),
        actor: &args.actor,
        parent,
    };
    let (parent_id, expected_parent_revision) = parent.unzip();
    let fingerprint = scope.fingerprint(&args.slug, &args.name);
    if args.direct || args.review.routine_agent() {
        let proof = CreateProof::Direct(DirectCreate {
            caller: Some(args.review.caller),
            role: None,
            version: 3,
            operation: KIND.to_owned(),
            workspace_id: scope.workspace.to_owned(),
            actor_ref: scope.actor.to_owned(),
            request_id: args.request_id.clone(),
            fingerprint: fingerprint.clone(),
            parent_id: parent_id.map(str::to_owned),
            expected_parent_revision: expected_parent_revision.map(str::to_owned),
        });
        return writes::execute(
            workspace,
            target,
            &Create {
                args,
                scope,
                fingerprint,
                proof,
            },
        );
    }
    writes::review::Request {
        kind: Kind::AreaCreate,
        actor: scope.actor,
        request_id: &args.request_id,
        fingerprint,
        scope: json!({"parent_id": parent_id, "expected_parent_revision": expected_parent_revision}),
        content: json!({"slug": args.slug, "name": args.name}),
        effect: if parent.is_some() {
            "Create one active child Area and advance the parent revision."
        } else {
            "Create one active root Area."
        },
    }
    .run(workspace, target, &args.review, |fingerprint, decision| {
        if decision.decision != "allow" {
            return Err(workflow::unverified());
        }
        let proof = CreateProof::Reviewed(Box::new(decision.evidence));
        writes::execute(workspace, target, &Create { args, scope, fingerprint, proof })
    })
}

impl Mutation for Create<'_> {
    type Guard = ();

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::AreaCreate,
            request_id: &self.args.request_id,
            area_id: self.scope.parent.map(|(parent, _)| parent),
            record_id: None,
            actor: self.scope.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.proof.authorization_ref(),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self
            .proof
            .verifies(self.scope, &self.args.request_id, &self.fingerprint, now)
        {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.proof, Kind::AreaCreate)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        if let Some((parent, _)) = self.scope.parent {
            super::select_area::<(String,)>(snapshot, "id", parent)?;
        }
        Ok(())
    }

    fn guard(&self, db: &mut Transaction<'_>, _: &mut Snapshot) -> Result<(), HiveError> {
        if let Some((parent, expected)) = self.scope.parent {
            require_active_area(db, parent, ARCHIVED)?;
            let revision: Option<String> = db
                .exec_first(
                    "SELECT revision FROM areas WHERE CAST(id AS BINARY) = ?",
                    (parent,),
                )
                .map_err(read_error)?;
            if revision.as_deref() != Some(expected) {
                return Err(stale());
            }
        }
        let exists: Option<String> = db
            .exec_first(
                format!("SELECT id FROM areas WHERE {SLUG_SCOPE} LIMIT 1"),
                (self.scope.parent.map(|(parent, _)| parent), &self.args.slug),
            )
            .map_err(read_error)?;
        if exists.is_some() {
            return Err(HiveError::new(
                ErrorCode::AlreadyExists,
                "The Area slug already exists in the selected root or sibling scope.",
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
        let area = new_uuid_v7(now)?;
        let revision = new_uuid_v7(now)?;
        let parent_id = self.scope.parent.map(|(parent, _)| parent);
        db.exec_drop(
            "INSERT INTO areas (id, parent_id, slug, name, revision) VALUES (?, ?, ?, ?, ?)",
            (
                &area,
                parent_id,
                &self.args.slug,
                &self.args.name,
                &revision,
            ),
        )
        .map_err(read_error)?;
        let parent_revision = if let Some((parent, expected)) = self.scope.parent {
            let new_revision = new_uuid_v7(now)?;
            db.exec_drop(
                "UPDATE areas SET revision = ? WHERE CAST(id AS BINARY) = ? AND CAST(revision AS BINARY) = ?",
                (&new_revision, parent, expected),
            ).map_err(read_error)?;
            if db.affected_rows() != 1 {
                return Err(stale());
            }
            Some(new_revision)
        } else {
            None
        };
        let result = CreateResult {
            version: 1,
            area_id: area.clone(),
            area_revision: revision,
            parent_id: parent_id.map(str::to_owned),
            parent_revision,
        };
        Ok(StagedMutation {
            record_id: area,
            result: writes::encode(&result, Kind::AreaCreate)?,
        })
    }
}

fn valid_slug(slug: &str) -> bool {
    slug.len() <= 100 && is_slug(slug)
}

fn invalid_parent() -> HiveError {
    invalid("Supply an exact --parent UUIDv7 and --if-match PARENT=REV together.")
}

fn stale() -> HiveError {
    HiveError::new(
        ErrorCode::StaleRevision,
        "The selected parent revision changed.",
    )
}

pub(in crate::dolt) struct ScopedCreate {
    result: CreateResult,
    expected: Option<String>,
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    parent: Option<&str>,
    area: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<ScopedCreate, HiveError> {
    let result: CreateResult =
        serde_json::from_str(&receipt.result).map_err(|_| workflow::unverified())?;
    let evidence: CreateProof =
        serde_json::from_str(&receipt.workflow_evidence).map_err(|_| workflow::unverified())?;
    let expected = evidence.expected_parent_revision();
    let valid_parent = match (parent, expected, result.parent_revision.as_deref()) {
        (None, None, None) => true,
        (Some(id), Some(before), Some(after)) => {
            is_uuid_v7(id)
                && id != result.area_id
                && valid_revision(before)
                && is_uuid_v7(after)
                && before != after
        }
        _ => false,
    };
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor,
        parent: parent.zip(expected),
    };
    if receipt.kind != KIND
        || !workflow::valid_ref(actor)
        || receipt.actor_ref != actor
        || result.version != 1
        || result.parent_id.as_deref() != parent
        || area.is_some_and(|id| id != result.area_id)
        || !is_uuid_v7(&result.area_id)
        || !is_uuid_v7(&result.area_revision)
        || !valid_parent
        || evidence.authorization_ref() != receipt.authorization_ref
        || !workflow::parse_time(&receipt.created_at)
            .is_some_and(|created| evidence.verifies(scope, request, &receipt.fingerprint, created))
    {
        return Err(workflow::unverified());
    }
    Ok(ScopedCreate {
        result,
        expected: expected.map(str::to_owned),
    })
}

pub(in crate::dolt) fn check_current_scope(
    snapshot: &mut Snapshot,
    scoped: &ScopedCreate,
) -> Result<(), HiveError> {
    let result = &scoped.result;
    let rows: Vec<(Option<String>,)> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT parent_id FROM areas AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
            )
        },
        (&result.area_id,),
    )?;
    if rows == [(result.parent_id.clone(),)] {
        Ok(())
    } else {
        Err(workflow::unverified())
    }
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
    let parent = result.parent_id.as_deref();
    let previous: Vec<String> = snapshot.exec_rows(
        |_| format!("SELECT id FROM areas AS OF '{base}' WHERE id = CAST(? AS CHAR) LIMIT 1"),
        (&result.area_id,),
    )?;
    let rows: Vec<(Option<String>, String, String, String, bool)> = snapshot.exec_rows(
        |_| {
            format!(
            "SELECT parent_id, slug, name, revision, (description IS NULL AND archived_at IS NULL)
             FROM areas AS OF '{introduced}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
        )
        },
        (&result.area_id,),
    )?;
    let [(stored_parent, slug, name, revision, true)] = rows.as_slice() else {
        return Err(workflow::unverified());
    };
    let bound_parent = parent.zip(scoped.expected.as_deref());
    let scope = Scope {
        workspace: &snapshot.workspace_id,
        actor: &receipt.actor_ref,
        parent: bound_parent,
    };
    if !previous.is_empty()
        || stored_parent.as_deref() != parent
        || revision != &result.area_revision
        || !valid_slug(slug)
        || !valid_title(name)
        || scope.fingerprint(slug, name) != receipt.fingerprint
    {
        return Err(workflow::unverified());
    }
    for (commit, expected) in [
        (base.as_str(), &[][..]),
        (introduced, &[result.area_id.as_str()][..]),
    ] {
        let matched: Vec<String> = snapshot.exec_rows(
            |_| format!("SELECT id FROM areas AS OF '{commit}' WHERE {SLUG_SCOPE} LIMIT 2"),
            (parent, slug),
        )?;
        if matched != expected {
            return Err(workflow::unverified());
        }
    }
    if let (Some((parent, expected)), Some(revision)) =
        (bound_parent, result.parent_revision.as_deref())
    {
        require_active_area_at(&mut snapshot.connection, parent, base, ARCHIVED)?;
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
            (expected, revision, parent),
        )?;
        if unchanged != [true] {
            return Err(workflow::unverified());
        }
    }
    verify_delta(
        &mut snapshot.connection,
        base,
        introduced,
        &[
            ("areas", 1, 0, u64::from(parent.is_some())),
            ("operation_receipts", 1, 0, 0),
        ],
    )?;
    Ok(VerifiedReceipt {
        result: json!(result),
        scope: json!({"area_id": result.area_id, "parent_id": parent}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_attribution_must_match_the_receipt_version() {
        let verifies = |version, mut proof: serde_json::Value| {
            proof["version"] = json!(version);
            proof["operation"] = json!(KIND);
            proof["workspace_id"] = json!("workspace");
            proof["actor_ref"] = json!("planner");
            proof["request_id"] = json!("request");
            proof["fingerprint"] = json!("fingerprint");
            let scope = Scope {
                workspace: "workspace",
                actor: "planner",
                parent: None,
            };
            serde_json::from_value::<CreateProof>(proof)
                .ok()
                .filter(|proof| {
                    proof.verifies(scope, "request", "fingerprint", OffsetDateTime::UNIX_EPOCH)
                })
                .map(|proof| proof.authorization_ref().to_owned())
        };
        for (version, proof, expected) in [
            (2, json!({}), "routine:operator"),
            (2, json!({"role": "queen"}), "routine:queen"),
            (3, json!({"caller": "operator"}), "routine:operator"),
            (3, json!({"caller": "agent"}), "routine:agent"),
        ] {
            assert_eq!(verifies(version, proof).as_deref(), Some(expected));
        }
        for (version, proof) in [
            (2, json!({"role": "overlord"})),
            (2, json!({"role": "unknown"})),
            (2, json!({"role": null})),
            (2, json!({"other": "field"})),
            (2, json!({"caller": "agent"})),
            (2, json!({"caller": "unknown"})),
            (3, json!({})),
            (3, json!({"role": "queen"})),
            (3, json!({"caller": "agent", "role": "queen"})),
        ] {
            assert_eq!(verifies(version, proof.clone()), None, "{proof}");
        }
    }
}
