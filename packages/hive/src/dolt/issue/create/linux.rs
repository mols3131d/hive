use mysql::{Transaction, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use super::{CommonOptions, DoltSuccess, ErrorCode, HiveError, IssueCreateArgs};
use crate::cli::WriteReview;
use crate::dolt::{
    DoltTarget, Snapshot,
    context_evidence::read_evidence_bytes,
    is_uuid, is_uuid_v7, read_error,
    receipt_history::{HistoricalReceipt, valid_sha256, verify_delta},
    records::is_issue_type,
    scope::{require_active_area, require_active_area_at},
    workflow,
    writes::{
        self, Kind, Mutation, Proof, StagedMutation, TextInput, VerifiedReceipt, WriteIdentity,
        digest, invalid, new_uuid_v7, valid_title,
    },
};
use crate::error::pending_commit_uncertain;
use crate::task_schema::TaskSchema;

pub(in crate::dolt) const KIND: &str = "issue.create";
const MAX_BODY_BYTES: usize = 256 * 1024;
const ARCHIVED_AREA: &str = "Task creation requires active Area ancestry.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct CreateResult {
    version: u8,
    area_id: String,
    issue_id: String,
    number: u64,
    issue_revision: String,
}

impl CreateResult {
    pub(in crate::dolt) fn check_current_scope(
        &self,
        snapshot: &mut Snapshot,
    ) -> Result<(), HiveError> {
        let owners: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT area_id FROM issues AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
                )
            },
            (&self.issue_id,),
        )?;
        if matches!(owners.as_slice(), [owner] if owner == &self.area_id) {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    pub(in crate::dolt) fn verify_write_effect(
        &self,
        snapshot: &mut Snapshot,
        introduced: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        verify_effect(snapshot, introduced, receipt, self)?;
        Ok(VerifiedReceipt {
            result: json!(self),
            scope: json!({"area_id": self.area_id, "issue_id": self.issue_id}),
        })
    }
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
    #[serde(default, skip_serializing, rename = "bot_id")]
    _legacy_identity: (),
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateScope {
    area_id: String,
}

type CreateProof = Proof<CreateEvidence, CreateScope>;

impl CreateProof {
    fn area(&self) -> &str {
        match self {
            Self::Reviewed(e) => &e.area_id,
            Self::Routine { scope, .. } => &scope.area_id,
        }
    }

    fn verifies(
        &self,
        workspace: &str,
        request: &str,
        fingerprint: &str,
        actor: &str,
        area: &str,
        now: OffsetDateTime,
    ) -> bool {
        match self {
            Self::Reviewed(e) => e.verifies(workspace, request, fingerprint, actor, area, now),
            Self::Routine { routine, scope } => {
                scope.area_id == area
                    && routine.verifies(Kind::Create, workspace, actor, request, fingerprint)
            }
        }
    }
}

impl CreateEvidence {
    fn verifies(
        &self,
        workspace: &str,
        request: &str,
        fingerprint: &str,
        actor: &str,
        area: &str,
        now: OffsetDateTime,
    ) -> bool {
        self.version == 1
            && self.operation == KIND
            && self.workspace_id == workspace
            && self.request_id == request
            && self.fingerprint == fingerprint
            && self.actor_ref == actor
            && self.area_id == area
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

pub(in crate::dolt) struct Input<'a> {
    pub(in crate::dolt) area: &'a str,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) request_id: &'a str,
    pub(in crate::dolt) kind: &'a str,
    pub(in crate::dolt) title: &'a str,
    pub(in crate::dolt) body: Option<TextInput<'a>>,
    // Only a historical draft replay may omit the schema.
    pub(in crate::dolt) schema: Option<&'a TaskSchema>,
    pub(in crate::dolt) acceptance: Option<&'a str>,
}

struct Create<'a> {
    request_id: &'a str,
    actor: &'a str,
    kind: &'a str,
    title: &'a str,
    area: &'a str,
    workspace: &'a str,
    body: Option<&'a str>,
    acceptance: Option<&'a str>,
    schema: Option<&'a TaskSchema>,
    fingerprint: String,
    decision: CreateProof,
}

pub(super) fn write(
    common: &CommonOptions,
    args: &IssueCreateArgs,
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
    args: &IssueCreateArgs,
    area: &str,
) -> Result<DoltSuccess, HiveError> {
    let schema = TaskSchema::resolve(
        args.schema.builtin.as_deref(),
        args.schema.schema_file.as_deref(),
        &args.schema.skills,
    )?;
    Input {
        schema: Some(&schema),
        area,
        actor: &args.actor,
        request_id: &args.request_id,
        body: args.file.as_deref().map(TextInput::File),
        kind: &args.kind,
        title: &args.title,
        acceptance: None,
    }
    .write(workspace, target, &args.review)
}

pub(in crate::dolt) fn require_storage(version: u32) -> Result<(), HiveError> {
    if version < crate::dolt::TASK_SCHEMA_VERSION {
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            "Task creation requires storage schema 3. Stop the workspace, run hive workspace migrate-project-slugs if on schema 1, then hive workspace migrate-task-schemas.",
        ));
    }
    Ok(())
}

impl Input<'_> {
    pub(in crate::dolt) fn write(
        self,
        workspace: &crate::workspace::config::Candidate,
        target: crate::workspace::runtime::RuntimeTarget<'_>,
        review: &WriteReview,
    ) -> Result<DoltSuccess, HiveError> {
        if let Some(schema) = self.schema {
            require_storage(workspace.storage_schema_version())?;
            schema.validate_selection()?;
            if review.preview {
                schema.require_enabled()?;
            }
        }
        let area = self.area;
        if !is_uuid_v7(area) || !is_uuid(self.request_id) || !workflow::valid_ref(self.actor) {
            return Err(invalid(
                "Select an exact Area UUIDv7, a request UUID and an actor reference.",
            ));
        }
        if !valid_title(self.title) {
            return Err(invalid(
                "Supply a nonblank Task title of at most 255 characters without control characters.",
            ));
        }
        let body = self.body.map(|input| input.read(read_body)).transpose()?;
        let body = body.as_deref();
        let acceptance = self.acceptance;
        if !is_issue_type(self.kind)
            || acceptance.is_some_and(|text| !crate::dolt::issue::update::valid_text(text))
        {
            return Err(invalid(
                "Supply a supported Task type and nonblank acceptance criteria when present.",
            ));
        }
        let bytes =
            body.map_or(0, str::len) + acceptance.map_or(0, |text| text.len() + self.title.len());
        if bytes > MAX_BODY_BYTES {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The Task body exceeds the supported byte limit.",
            ));
        }
        let body_sha256 = body.map(|text| digest(text.as_bytes()));
        let mut content =
            json!({"type": self.kind, "title": self.title, "body_sha256": body_sha256});
        if let Some(schema) = self.schema {
            content["schema"] = json!(schema);
        }
        if let Some(text) = acceptance {
            content["acceptance_sha256"] = json!(digest(text.as_bytes()));
        }
        writes::review::Request {
            kind: Kind::Create,
            actor: self.actor,
            request_id: self.request_id,
            fingerprint: fingerprint(
                workspace.workspace_id(),
                area,
                self.actor,
                self.kind,
                self.title,
                body_sha256.as_deref(),
                acceptance,
                self.schema,
            ),
            scope: json!({"area_id": area}),
            content,
            effect: "Allocate one Task number and create a backlog Task in the selected Area.",
        }
        .run_routine(workspace, target, review, |fingerprint, decision| {
            let create = Create {
                request_id: self.request_id,
                actor: self.actor,
                title: self.title,
                kind: self.kind,
                area,
                workspace: workspace.workspace_id(),
                body,
                acceptance,
                schema: self.schema,
                fingerprint,
                decision,
            };
            writes::execute(workspace, target, &create)
        })
    }
}

fn read_body(path: &std::path::Path) -> Result<String, HiveError> {
    let bytes = read_evidence_bytes(path, MAX_BODY_BYTES).map_err(|error| {
        let message = if matches!(error.code, ErrorCode::ContextLimit) {
            "The Task body exceeds the supported byte limit."
        } else {
            "Could not read the explicit regular Task body file."
        };
        HiveError::new(error.code, message)
    })?;
    String::from_utf8(bytes).map_err(|_| invalid("The Task body must be UTF-8."))
}

#[allow(clippy::too_many_arguments)]
fn fingerprint(
    workspace: &str,
    area: &str,
    actor: &str,
    kind: &str,
    title: &str,
    body_sha256: Option<&str>,
    acceptance: Option<&str>,
    schema: Option<&TaskSchema>,
) -> String {
    // The first two encodings remain verifiable after a storage upgrade.
    let payload = match (schema, acceptance) {
        (Some(schema), _) => json!([
            3,
            KIND,
            workspace,
            area,
            actor,
            kind,
            title,
            body_sha256,
            acceptance.map(|text| digest(text.as_bytes())),
            [&schema.name, &schema.artifacts, &schema.skills]
        ]),
        (None, None) => json!([1, KIND, workspace, area, actor, kind, title, body_sha256]),
        (None, Some(text)) => json!([
            2,
            KIND,
            workspace,
            area,
            actor,
            kind,
            title,
            body_sha256,
            digest(text.as_bytes())
        ]),
    };
    digest(payload.to_string().as_bytes())
}

impl Mutation for Create<'_> {
    type Guard = u64;

    fn routine(&self) -> Option<&writes::Routine> {
        self.decision.routine()
    }

    fn identity(&self) -> WriteIdentity<'_> {
        WriteIdentity {
            kind: Kind::Create,
            request_id: self.request_id,
            area_id: Some(self.area),
            record_id: None,
            actor: self.actor,
            fingerprint: &self.fingerprint,
            authorization_ref: self.decision.authorization_ref(|e| &e.authorization_ref),
        }
    }

    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        if self.decision.verifies(
            self.workspace,
            self.request_id,
            &self.fingerprint,
            self.actor,
            self.area,
            now,
        ) {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn evidence(&self) -> Result<String, HiveError> {
        writes::encode(&self.decision, Kind::Create)
    }

    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError> {
        let areas: Vec<String> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT id FROM areas AS OF '{commit}' WHERE CAST(id AS BINARY) = ? LIMIT 2"
                )
            },
            (self.area,),
        )?;
        if matches!(areas.as_slice(), [area] if area == self.area) {
            Ok(())
        } else {
            Err(workflow::unverified())
        }
    }

    fn guard(&self, db: &mut Transaction<'_>, snapshot: &mut Snapshot) -> Result<u64, HiveError> {
        require_storage(snapshot.storage_schema_version)?;
        self.schema
            .ok_or_else(|| invalid("Start a new Task draft with --builtin or --schema-file."))?
            .require_enabled()?;
        require_active_area(db, self.area, ARCHIVED_AREA)?;
        let next: Option<u64> = db.query_first(
            "SELECT next_value FROM workspace_counters WHERE CAST(name AS BINARY) = 'issue_number'",
        ).map_err(read_error)?;
        let number = next
            .filter(|number| *number > 0)
            .ok_or_else(invalid_counter)?;
        if number.checked_add(1).is_none() {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "The Task number counter is exhausted.",
            ));
        }

        let live: Option<u64> = db
            .exec_first(
                "SELECT number FROM issues WHERE number >= ? ORDER BY number LIMIT 1",
                (number,),
            )
            .map_err(read_error)?;
        if live.is_some() {
            return Err(invalid_counter());
        }
        let retained: Vec<u64> = snapshot.exec_rows(
            |commit| {
                format!(
                    "SELECT 1 FROM dolt_diff_issues AS OF '{commit}'
                 WHERE from_number >= ? OR to_number >= ? LIMIT 1"
                )
            },
            (number, number),
        )?;
        if !retained.is_empty() {
            return Err(invalid_counter());
        }
        // Dolt 2.7.6 can stop this iterator at a schema boundary and return
        // an empty result with a warning. Read diagnostics on the same
        // session before any other query replaces them.
        if snapshot
            .connection
            .query_first::<mysql::Row, _>("SHOW WARNINGS LIMIT 1")
            .map_err(read_error)?
            .is_some()
        {
            return Err(HiveError::new(
                ErrorCode::InvalidRecord,
                "Retained Task number history could not be verified.",
            ));
        }
        Ok(number)
    }

    fn stage(
        &self,
        db: &mut Transaction<'_>,
        number: u64,
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError> {
        let result = CreateResult {
            version: 1,
            area_id: self.area.to_owned(),
            issue_id: new_uuid_v7(now)?,
            number,
            issue_revision: new_uuid_v7(now)?,
        };
        db.exec_drop(
            "UPDATE workspace_counters SET next_value = ?
             WHERE CAST(name AS BINARY) = 'issue_number' AND next_value = ?",
            (number.checked_add(1).ok_or_else(invalid_counter)?, number),
        )
        .map_err(read_error)?;
        if db.affected_rows() != 1 {
            return Err(invalid_counter());
        }
        db.exec_drop(
            "INSERT INTO issues (id, number, area_id, title, body, acceptance_criteria, type, status, revision, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, 'backlog', ?, ?, ?)",
            (&result.issue_id, number, self.area, self.title, self.body, self.acceptance, self.kind, &result.issue_revision, sql_time, sql_time),
        ).map_err(read_error)?;
        let schema = self.schema.ok_or_else(workflow::unverified)?;
        db.exec_drop(
            "INSERT INTO task_schemas (issue_id, schema_json) VALUES (?, ?)",
            (&result.issue_id, writes::encode(schema, Kind::Create)?),
        )
        .map_err(read_error)?;
        let encoded = writes::encode(&result, Kind::Create)?;
        Ok(StagedMutation {
            record_id: result.issue_id,
            result: encoded,
        })
    }
}

fn invalid_counter() -> HiveError {
    HiveError::new(
        ErrorCode::InvalidRecord,
        "The exact Task number counter is missing, invalid or stale.",
    )
}

pub(in crate::dolt) fn check_scope(
    snapshot: &Snapshot,
    request: &str,
    area: &str,
    issue: Option<&str>,
    actor: &str,
    receipt: &HistoricalReceipt,
) -> Result<CreateResult, HiveError> {
    if receipt.kind != KIND || receipt.actor_ref != actor {
        return Err(workflow::unverified());
    }
    let result = receipt.decode_result::<CreateResult>();
    let evidence = receipt.decode_evidence::<CreateProof>();
    // Either readable payload can establish a scope denial independently.
    if result
        .as_ref()
        .is_ok_and(|r| r.area_id != area || issue.is_some_and(|id| id != r.issue_id))
        || evidence.as_ref().is_ok_and(|e| e.area() != area)
    {
        return Err(workflow::unverified());
    }
    let (result, evidence) = (result?, evidence?);
    if result.version != 1
        || !is_uuid_v7(&result.issue_id)
        || !is_uuid_v7(&result.issue_revision)
        || result.number == 0
        || evidence.authorization_ref(|e| &e.authorization_ref) != receipt.authorization_ref
        || !workflow::parse_time(&receipt.created_at).is_some_and(|created| {
            evidence.verifies(
                &snapshot.workspace_id,
                request,
                &receipt.fingerprint,
                actor,
                area,
                created,
            )
        })
    {
        return Err(pending_commit_uncertain());
    }
    Ok(result)
}

pub(in crate::dolt) fn verify_effect(
    snapshot: &mut Snapshot,
    introduced: &str,
    receipt: &HistoricalReceipt,
    result: &CreateResult,
) -> Result<(), HiveError> {
    // Both literals were validated by receipt_introduction.
    let counter = |snapshot: &mut Snapshot, commit: &str| {
        snapshot.exec_rows::<u64, _>(
            |_| {
                format!(
                    "SELECT next_value FROM workspace_counters AS OF '{commit}'
                         WHERE CAST(name AS BINARY) = 'issue_number' LIMIT 2"
                )
            },
            (),
        )
    };
    let base = &receipt.base_commit;
    // A later archive does not invalidate a creation that was allowed at its base.
    require_active_area_at(
        &mut snapshot.connection,
        &result.area_id,
        base,
        ARCHIVED_AREA,
    )?;
    let before = counter(snapshot, base)?;
    let after = counter(snapshot, introduced)?;
    let base_issues: Vec<String> = snapshot.exec_rows(
        |_| format!("SELECT id FROM issues AS OF '{base}' WHERE CAST(id AS BINARY) = ? OR number = ? LIMIT 1"),
        (&result.issue_id, result.number),
    )?;
    type IssueRow = (
        String,
        u64,
        String,
        String,
        String,
        String,
        bool,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<IssueRow> = snapshot.exec_rows(
        |_| {
            format!(
                "SELECT area_id, number, revision, type, status, title,
                (created_at = updated_at AND DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s.%fZ') = ?
                 AND parent_id IS NULL AND priority IS NULL
                 AND hold_reason IS NULL AND closed_at IS NULL AND closed_by_ref IS NULL
                 AND resolution_note IS NULL AND NOT EXISTS (
                   SELECT 1 FROM issue_claims AS OF '{introduced}' WHERE issue_id = i.id)),
                CASE WHEN body IS NULL THEN NULL
                     WHEN OCTET_LENGTH(body) + COALESCE(OCTET_LENGTH(acceptance_criteria) + OCTET_LENGTH(title), 0) <= ? THEN LOWER(SHA2(CAST(body AS BINARY), 256))
                     ELSE '' END, acceptance_criteria
             FROM issues AS OF '{introduced}' i WHERE CAST(id AS BINARY) = ? LIMIT 2"
            )
        },
        (&receipt.created_at, MAX_BODY_BYTES, &result.issue_id),
    )?;
    let [(area, number, revision, kind, status, title, true, body_sha256, acceptance)] =
        rows.as_slice()
    else {
        return Err(workflow::unverified());
    };
    if before != [result.number]
        || !matches!(after.as_slice(), [next] if result.number.checked_add(1) == Some(*next))
        || !base_issues.is_empty()
        || area != &result.area_id
        || number != &result.number
        || revision != &result.issue_revision
        || status != "backlog"
        || !is_issue_type(kind)
        || !valid_title(title)
        || body_sha256
            .as_deref()
            .is_some_and(|hash| !valid_sha256(hash))
        || acceptance
            .as_deref()
            .is_some_and(|text| !crate::dolt::issue::update::valid_text(text))
    {
        return Err(workflow::unverified());
    }
    let workspace = snapshot.workspace_id.clone();
    let matches = |schema: Option<&TaskSchema>| {
        fingerprint(
            &workspace,
            area,
            &receipt.actor_ref,
            kind,
            title,
            body_sha256.as_deref(),
            acceptance.as_deref(),
            schema,
        ) == receipt.fingerprint
    };
    let mut delta = vec![("issues", 1, 0, 0), ("operation_receipts", 1, 0, 0)];
    // Old introductions may predate the table itself. The exact delta also
    // excludes attaching any schema under an old, schema-less fingerprint.
    if !matches(None) {
        let (schema, _) =
            crate::dolt::artifact::named::schema(snapshot, introduced, &result.issue_id)?
                .ok_or_else(workflow::unverified)?;
        if !matches(Some(&schema))
            || crate::dolt::artifact::named::schema(snapshot, base, &result.issue_id)?.is_some()
        {
            return Err(workflow::unverified());
        }
        delta.push(("task_schemas", 1, 0, 0));
    }
    delta.push(("workspace_counters", 0, 0, 1));
    verify_delta(&mut snapshot.connection, base, introduced, &delta)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_proofs_preserve_both_historical_encodings() {
        let fingerprint_for = |criteria, schema| {
            fingerprint("w", "a", "actor", "task", "title", None, criteria, schema)
        };
        assert_eq!(
            fingerprint_for(None, None),
            digest(br#"[1,"issue.create","w","a","actor","task","title",null]"#)
        );
        let accepted = digest(b"criteria");
        assert_eq!(
            fingerprint_for(Some("criteria"), None),
            digest(
                format!(r#"[2,"issue.create","w","a","actor","task","title",null,"{accepted}"]"#)
                    .as_bytes()
            )
        );
        let schema = TaskSchema::from_snapshot(
            br#"{"name":"audit","artifacts":["a.md"],"skills":["one","two"]}"#,
        )
        .unwrap();
        assert_eq!(fingerprint_for(Some("criteria"), Some(&schema)),
            digest(format!(r#"[3,"issue.create","w","a","actor","task","title",null,"{accepted}",["audit",["a.md"],["one","two"]]]"#).as_bytes()));
    }

    #[test]
    fn pre_snapshot_workspaces_need_explicit_migration() {
        for version in [1, 2] {
            let error = require_storage(version).unwrap_err();
            assert!(matches!(error.code, ErrorCode::SchemaIncompatible));
            assert!(error.to_string().contains("migrate-task-schemas"));
        }
        require_storage(3).unwrap();
    }
}
