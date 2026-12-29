//! Exclusive publication and same-launch reconciliation for typed Dolt writes.

mod authorization;
mod kind;
mod pending;
pub(super) mod public;
pub(super) use public::TASK_OPERATIONS;
mod receipt;
pub(super) mod review;
mod transfer;

pub(super) use authorization::{
    Attribution, Decision, LegacyRole, Proof, Routine, read_decision, read_workflow_object,
};
pub(super) use kind::Kind;
pub(crate) use pending::Pending;
use receipt::confirm;
pub(super) use receipt::{PlanningInspection, VerifiedReceipt};
pub(crate) use transfer::verify_transfer_receipts;

use std::borrow::Cow;
use std::path::Path;

use mysql::{Transaction, TxOpts, prelude::Queryable};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::{
    DoltSuccess, Snapshot,
    context_resolve::observe_time,
    read_error,
    receipt_history::{HistoricalReceipt, has_receipt_history, receipt_at, typed_write_receipt_at},
    workflow,
};
use crate::diagnostics::{self, Stage};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain as uncertain};
use crate::workspace::config::Candidate;
use crate::workspace::runtime::{RuntimeTarget, WriterRuntime, token, with_writer_runtime};

pub(super) struct WriteIdentity<'a> {
    pub(super) kind: Kind,
    pub(super) request_id: &'a str,
    pub(super) area_id: Option<&'a str>,
    pub(super) record_id: Option<&'a str>,
    pub(super) actor: &'a str,
    pub(super) fingerprint: &'a str,
    pub(super) authorization_ref: &'a str,
}

pub(super) struct StagedMutation {
    pub(super) record_id: String,
    pub(super) result: String,
}

pub(super) trait Mutation {
    type Guard;

    fn routine(&self) -> Option<&Routine> {
        None
    }
    fn identity(&self) -> WriteIdentity<'_>;
    fn verify_decision(&self, now: OffsetDateTime) -> Result<(), HiveError>;
    fn evidence(&self) -> Result<String, HiveError>;
    // Runs under the writer lock at the new-write boundary.
    fn write_evidence(&self, now: OffsetDateTime) -> Result<String, HiveError> {
        self.verify_decision(now)?;
        self.evidence()
    }
    // Runs under the writer lock before reading history and before returning a replay.
    fn verify_locked_authorization(&self, now: OffsetDateTime) -> Result<(), HiveError> {
        self.verify_decision(now)
    }
    // Revocable delegations must still match the staged receipt at commit time.
    fn verify_commit_delegation(&self, _staged_evidence: &str) -> Result<(), HiveError> {
        Ok(())
    }
    fn check_scope(&self, snapshot: &mut Snapshot) -> Result<(), HiveError>;
    fn verify_replay_decision(
        &self,
        _snapshot: &mut Snapshot,
        _base: &str,
    ) -> Result<(), HiveError> {
        Ok(())
    }
    fn guard(
        &self,
        db: &mut Transaction<'_>,
        snapshot: &mut Snapshot,
    ) -> Result<Self::Guard, HiveError>;
    fn stage(
        &self,
        db: &mut Transaction<'_>,
        guard: Self::Guard,
        now: OffsetDateTime,
        sql_time: &str,
    ) -> Result<StagedMutation, HiveError>;
}

impl Pending {
    /// The caller must establish that the prior transaction cannot still
    /// publish and open a fresh, verified snapshot before resolving the marker.
    pub(crate) fn resolve(&self, snapshot: &mut Snapshot) -> Result<&'static str, HiveError> {
        if confirm(snapshot, self)?.is_some() {
            return Ok("confirmed");
        }
        if snapshot.commit != self.base_commit || has_receipt_history(snapshot, &self.request_id)? {
            return Err(uncertain());
        }
        require_clean(&mut snapshot.connection, &self.base_commit)?;
        Ok("rolled_back")
    }
}

pub(super) fn execute<'a>(
    workspace: &Candidate,
    target: impl Into<RuntimeTarget<'a>>,
    mutation: &impl Mutation,
) -> Result<DoltSuccess, HiveError> {
    let request = mutation.identity();
    diagnostics::stage(Stage::Workflow);
    mutation.verify_decision(observe_time()?)?;
    with_writer_runtime(workspace, target, |runtime, snapshot| {
        diagnostics::stage(Stage::Workflow);
        mutation.verify_locked_authorization(observe_time()?)?;
        mutation.check_scope(snapshot)?;
        if let Some(recovered) = reconcile(runtime, workspace.workspace_id())? {
            *snapshot = recovered;
            mutation.check_scope(snapshot)?;
        }
        diagnostics::stage(Stage::Receipt);
        require_clean(&mut snapshot.connection, &snapshot.commit)?;
        let commit = snapshot.commit.clone();
        let existing = match request.kind {
            Kind::Create
            | Kind::Update
            | Kind::ArtifactCreate
            | Kind::ArtifactUpdate
            | Kind::Linked(_) => typed_write_receipt_at(snapshot, request.request_id, &commit),
            _ => receipt_at(snapshot, request.request_id, &commit, None),
        }
        .map_err(|_| uncertain())?;
        mutation.verify_decision(observe_time()?)?;
        let (outcome, base, introduced, verified) = if let Some(receipt) = existing {
            let (introduced, result) = receipt::replay(snapshot, mutation, &request, &receipt)?;
            require_clean(&mut snapshot.connection, &commit)?;
            runtime.check()?;
            mutation.verify_locked_authorization(observe_time()?)?;
            ("replayed", receipt.base_commit, introduced, result)
        } else {
            if has_receipt_history(snapshot, request.request_id).map_err(|_| uncertain())? {
                return Err(uncertain());
            }
            let (introduced, result) = apply(runtime, mutation, snapshot, &commit)?;
            ("confirmed", commit.clone(), introduced, result)
        };
        diagnostics::stage(Stage::Receipt);
        diagnostics::receipt(outcome);
        let VerifiedReceipt { result, scope } = verified;
        Ok(DoltSuccess {
            context: json!({
                "workspace_id": workspace.workspace_id(),
                "db_commit": if outcome == "confirmed" { &introduced } else { &commit },
                "policy_revision": workspace.policy_revision(),
                "scope": public::fields(scope),
            }),
            data: json!({
                "request_id": request.request_id, "kind": public::operation(request.kind.name()), "outcome": outcome,
                "base_commit": base, "confirmed_commit": introduced, "result": public::fields(result),
            }),
        })
    })
    .map_err(|error| {
        if matches!(request.kind, Kind::Note) && matches!(error.code, ErrorCode::CommitUncertain) {
            HiveError::new(
                ErrorCode::CommitUncertain,
                "The pending Task note outcome could not be established.",
            )
        } else {
            error
        }
    })
}

fn apply(
    runtime: &WriterRuntime<'_>,
    mutation: &impl Mutation,
    snapshot: &mut Snapshot,
    base: &str,
) -> Result<(String, VerifiedReceipt), HiveError> {
    let request = mutation.identity();
    let mut writer = open_verified_writer(runtime, request.kind, request.area_id, false)?;
    diagnostics::stage(Stage::Write);
    require_clean(&mut writer.connection, base)?;
    let db = &mut writer.connection;
    let session_id = visible_session(db, None)?;
    db.query_drop("SET SESSION dolt_transaction_commit=1")
        .map_err(read_error)?;
    db.query_drop("SET SESSION dolt_force_transaction_commit=0")
        .map_err(read_error)?;
    let mut tx = db
        .start_transaction(TxOpts::default())
        .map_err(read_error)?;
    require_clean(&mut tx, base)?;
    diagnostics::stage(Stage::Validation);
    let guard = mutation.guard(&mut tx, snapshot)?;

    let observed = observe_time()?;
    let now = observed
        .replace_nanosecond(observed.nanosecond() / 1000 * 1000)
        .expect("valid microsecond adjustment");
    let workflow_evidence = mutation.write_evidence(now)?;
    let timestamp = workflow::format_observed_at(now);
    let sql_time = timestamp[..26].replace('T', " ");
    diagnostics::stage(Stage::Write);
    let staged = mutation.stage(&mut tx, guard, now, &sql_time)?;
    let receipt = HistoricalReceipt {
        fingerprint: request.fingerprint.to_owned(),
        base_commit: base.to_owned(),
        created_at: format!("{}Z", &timestamp[..26]),
        kind: request.kind.name().to_owned(),
        authorization_ref: request.authorization_ref.to_owned(),
        actor_ref: request.actor.to_owned(),
        workflow_evidence,
        result: staged.result,
    };
    tx.exec_drop(
        "INSERT INTO operation_receipts (request_id, kind, fingerprint, actor_ref,
         authorization_ref, workflow_evidence_json, base_commit, result_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            request.request_id,
            &receipt.kind,
            &receipt.fingerprint,
            &receipt.actor_ref,
            &receipt.authorization_ref,
            &receipt.workflow_evidence,
            base,
            &receipt.result,
            &sql_time,
        ),
    )
    .map_err(read_error)?;

    let marker = Pending::from_staged_write(
        &request,
        staged.record_id,
        &snapshot.workspace_id,
        runtime.launch_nonce(),
        session_id,
        base,
        &receipt,
    );
    let entry = runtime
        .publish_pending(encode(&marker, request.kind)?.as_bytes())
        .map_err(|_| uncertain())?;
    diagnostics::stage(Stage::Workflow);
    mutation.verify_decision(observe_time()?)?;
    runtime.check().map_err(|_| uncertain())?;
    if let Err(error) = mutation.verify_commit_delegation(&receipt.workflow_evidence) {
        // An acknowledged ROLLBACK ends this transaction. Keep its marker
        // unless committed history and the authoritative working set agree.
        diagnostics::stage(Stage::Recovery);
        tx.rollback().map_err(|_| uncertain())?;
        drop(writer);
        let mut rolled_back = runtime.open(false).map_err(|_| uncertain())?;
        diagnostics::stage(Stage::Recovery);
        if marker.resolve(&mut rolled_back).map_err(|_| uncertain())? != "rolled_back" {
            return Err(uncertain());
        }
        runtime.clear_pending(entry).map_err(|_| uncertain())?;
        diagnostics::recovered("rolled_back");
        diagnostics::stage(Stage::Workflow);
        return Err(error);
    }
    diagnostics::stage(Stage::Commit);
    tx.commit().map_err(|_| uncertain())?;
    drop(writer);

    let mut confirmed = runtime.open(false).map_err(|_| uncertain())?;
    diagnostics::stage(Stage::Confirmation);
    let result = confirm(&mut confirmed, &marker)
        .map_err(|_| uncertain())?
        .ok_or_else(uncertain)?;
    runtime.clear_pending(entry).map_err(|_| uncertain())?;
    Ok(result)
}

fn reconcile(runtime: &WriterRuntime<'_>, workspace: &str) -> Result<Option<Snapshot>, HiveError> {
    if !runtime.has_pending()? {
        return Ok(None);
    }
    diagnostics::stage(Stage::Recovery);
    let entry = runtime
        .pending()
        .map_err(|_| uncertain())?
        .ok_or_else(uncertain)?;
    let marker = Pending::read(&entry.bytes, workspace, runtime.launch_nonce())?;
    let kind = marker.operation()?;
    let mut observer = open_verified_writer(runtime, kind, marker.area_scope(kind), true)?;
    diagnostics::stage(Stage::Recovery);
    visible_session(&mut observer.connection, Some(marker.session_id)).map_err(|_| uncertain())?;

    // Take a fresh committed snapshot after positive same-launch session evidence.
    let mut snapshot = runtime.open(false).map_err(|_| uncertain())?;
    diagnostics::stage(Stage::Recovery);
    let outcome = marker.resolve(&mut snapshot).map_err(|_| uncertain())?;
    runtime.clear_pending(entry).map_err(|_| uncertain())?;
    diagnostics::recovered(outcome);
    Ok(Some(snapshot))
}

fn open_verified_writer(
    runtime: &WriterRuntime<'_>,
    kind: Kind,
    area: Option<&str>,
    pending: bool,
) -> Result<Snapshot, HiveError> {
    let mut writer = runtime.open(true)?;
    let grantee = runtime.writer_grantee();
    let grants: Vec<(String, String, String)> = writer
        .connection
        .exec(
            "SELECT GRANTEE, TABLE_NAME, PRIVILEGE_TYPE FROM information_schema.TABLE_PRIVILEGES
         WHERE TABLE_SCHEMA = 'db' AND GRANTEE = ?
         AND TABLE_NAME IN ('issues', 'issue_updates', 'workspace_counters', 'operation_receipts', 'task_schemas',
                            'artifacts', 'artifact_areas', 'artifact_issues', 'areas', 'projects', 'project_issues', 'issue_dependencies', 'bots', 'issue_claims')",
            (&grantee,),
        )
        .map_err(read_error)?;
    if kind.grants(area).iter().all(|&(table, privilege)| {
        // A pending historical create may predate the schema table.
        (pending
            && table == "task_schemas"
            && writer.storage_schema_version < super::TASK_SCHEMA_VERSION)
            || grants
                .iter()
                .any(|row| row.0 == grantee && row.1 == table && row.2 == privilege)
    }) && grants
        .iter()
        .all(|(_, table, privilege)| table != "task_schemas" || privilege == "INSERT")
        && (!kind.is_dependency()
            || grants.iter().all(|(_, table, privilege)| {
                table != "issue_dependencies" || matches!(privilege.as_str(), "INSERT" | "DELETE")
            }))
    {
        return Ok(writer);
    }
    let guidance = if pending {
        "Use explicit workspace stop to preserve the pending request, then complete reviewed recovery before workspace start."
    } else {
        "Use explicit workspace stop, then workspace start with the updated Hive binary."
    };
    Err(HiveError::new(
        ErrorCode::RuntimeUnavailable,
        format!(
            "The owned Dolt launch lacks the required {} writer grants. {guidance}",
            kind.label()
        ),
    ))
}

pub(super) fn encode(value: &impl Serialize, kind: Kind) -> Result<String, HiveError> {
    serde_json::to_string(value).map_err(|_| {
        HiveError::new(
            ErrorCode::InternalError,
            format!("Could not encode the {} record.", kind.label()),
        )
    })
}

pub(super) fn require_clean(db: &mut impl Queryable, base: &str) -> Result<(), HiveError> {
    let status: Option<(String, String, bool)> = db
        .query_first(
            "SELECT ACTIVE_BRANCH(), DOLT_HASHOF('HEAD'), EXISTS(SELECT 1 FROM dolt_status)",
        )
        .map_err(read_error)?;
    if matches!(status, Some((branch, head, false)) if branch == "main" && head == base) {
        Ok(())
    } else {
        Err(HiveError::new(
            ErrorCode::DirtyConflict,
            "The selected main HEAD or working set changed.",
        ))
    }
}

fn visible_session(db: &mut impl Queryable, prior: Option<u64>) -> Result<u64, HiveError> {
    let observation: Option<(u64, bool, bool)> = db
        .exec_first(
            "SELECT CONNECTION_ID(),
           EXISTS(SELECT 1 FROM information_schema.PROCESSLIST WHERE ID = CONNECTION_ID()),
           EXISTS(SELECT 1 FROM information_schema.PROCESSLIST WHERE ID = ?)",
            (prior.unwrap_or(0),),
        )
        .map_err(read_error)?;
    match observation {
        Some((id, true, false)) if id != 0 && Some(id) != prior => Ok(id),
        _ => Err(uncertain()),
    }
}

pub(crate) fn new_uuid_v7(now: OffsetDateTime) -> Result<String, HiveError> {
    let random = token()?;
    let millis = (now.unix_timestamp_nanos() / 1_000_000) as u64;
    let time = format!("{millis:012x}");
    Ok(format!("{}-{}-7{}", &time[..8], &time[8..], &random[15..]))
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn invalid(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::InvalidArgument, message)
}

// Read explicit files only after operation-specific metadata checks.
// Drafts already hold the exact bytes reviewed by the caller.
pub(super) enum TextInput<'a> {
    File(&'a Path),
    Draft(&'a str),
}

impl<'a> TextInput<'a> {
    pub(super) fn read(
        self,
        read_file: impl FnOnce(&Path) -> Result<String, HiveError>,
    ) -> Result<Cow<'a, str>, HiveError> {
        match self {
            Self::File(path) => read_file(path).map(Cow::Owned),
            Self::Draft(text) => Ok(Cow::Borrowed(text)),
        }
    }
}

pub(super) fn matched_revision<'a>(id: &str, value: &'a str) -> Option<&'a str> {
    let (target, revision) = value.split_once('=')?;
    (target == id).then_some(revision)
}

pub(super) fn valid_revision(revision: &str) -> bool {
    revision.chars().count() <= 36 && workflow::valid_ref(revision)
}

pub(super) fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.chars().count() <= 255 && !title.chars().any(char::is_control)
}
