//! Exclusive publication and same-launch reconciliation for typed Dolt writes.

mod pending;
pub(super) mod review;

pub(crate) use pending::Pending;

use std::path::Path;

use mysql::{Transaction, TxOpts, prelude::Queryable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::{
    DoltSuccess, Snapshot,
    area::create as area_create,
    artifact::{create as artifact_create, linked, update as artifact_update},
    bot::{register as bot_register, retire as bot_retire},
    context_evidence::read_evidence_bytes,
    context_resolve::observe_time,
    context_workflow as workflow, is_uuid, is_uuid_v7, issue_create, issue_dependency,
    issue_note_receipt, issue_parent, issue_transition, issue_update,
    project::planning::{self, add_issue},
    read_error,
    receipt_history::{
        HistoricalReceipt, has_receipt_history, original_for_refusal, receipt_at,
        receipt_introduction, typed_write_receipt_at, valid_sha256,
    },
};
use crate::diagnostics::{self, Stage};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain as uncertain};
use crate::workspace_config::Candidate;
use crate::workspace_runtime::{RuntimeTarget, WriterRuntime, token, with_writer_runtime};

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) enum Kind {
    #[serde(rename = "issue.note")]
    Note,
    #[serde(rename = "issue.create")]
    Create,
    #[serde(rename = "issue.update")]
    Update,
    #[serde(rename = "artifact.create")]
    ArtifactCreate,
    #[serde(rename = "artifact.update")]
    ArtifactUpdate,
    #[serde(rename = "area.create")]
    AreaCreate,
    #[serde(rename = "project.create")]
    ProjectCreate,
    #[serde(rename = "project.add-issue")]
    ProjectAddIssue,
    #[serde(rename = "project.set-slug")]
    ProjectSetSlug,
    #[serde(rename = "issue.add-dependency")]
    DependencyAdd,
    #[serde(rename = "issue.remove-dependency")]
    DependencyRemove,
    #[serde(rename = "issue.set-parent")]
    SetParent,
    #[serde(rename = "bot.register")]
    BotRegister,
    #[serde(rename = "bot.retire")]
    BotRetire,
    #[serde(untagged)]
    Transition(issue_transition::Operation),
    #[serde(untagged)]
    Linked(linked::Operation),
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Note => super::issue_note_fingerprint::KIND,
            Self::Create => issue_create::KIND,
            Self::Update => issue_update::KIND,
            Self::Linked(op) => op.name(),
            Self::ArtifactCreate => artifact_create::KIND,
            Self::ArtifactUpdate => artifact_update::KIND,
            Self::AreaCreate => area_create::KIND,
            Self::ProjectCreate => planning::CREATE,
            Self::ProjectAddIssue => add_issue::KIND,
            Self::ProjectSetSlug => planning::SET_SLUG,
            Self::DependencyAdd => "issue.add-dependency",
            Self::DependencyRemove => "issue.remove-dependency",
            Self::BotRegister => bot_register::KIND,
            Self::BotRetire => bot_retire::KIND,
            Self::Transition(operation) => operation.name(),
            Self::SetParent => "issue.set-parent",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Note => "Issue note",
            Self::Create => "Issue create",
            Self::Update => "Issue update",
            Self::Linked(op) => op.name(),
            Self::ArtifactCreate => "Artifact create",
            Self::ArtifactUpdate => "Artifact update",
            Self::AreaCreate => "Area create",
            Self::ProjectCreate => "Project create",
            Self::ProjectAddIssue => "Project add-issue",
            Self::ProjectSetSlug => "Project set-slug",
            Self::DependencyAdd | Self::DependencyRemove => "Issue dependency",
            Self::BotRegister => "Bot register",
            Self::BotRetire => "Bot retire",
            Self::SetParent => "Issue set-parent",
            Self::Transition(operation) => operation.label(),
        }
    }

    fn is_dependency(self) -> bool {
        matches!(self, Self::DependencyAdd | Self::DependencyRemove)
    }

    fn grants(self, area: Option<&str>) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Transition(operation) => operation.grants(),
            Self::Linked(op) => op.grants(),
            Self::Note => &[
                ("issues", "UPDATE"),
                ("issue_updates", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::Update | Self::SetParent => {
                &[("issues", "UPDATE"), ("operation_receipts", "INSERT")]
            }
            Self::DependencyAdd => &[
                ("issues", "UPDATE"),
                ("operation_receipts", "INSERT"),
                ("issue_dependencies", "INSERT"),
            ],
            Self::DependencyRemove => &[
                ("issues", "UPDATE"),
                ("operation_receipts", "INSERT"),
                ("issue_dependencies", "DELETE"),
            ],
            Self::Create => &[
                ("issues", "INSERT"),
                ("workspace_counters", "UPDATE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::ArtifactCreate if area.is_some() => &[
                ("artifacts", "INSERT"),
                ("artifact_areas", "INSERT"),
                ("areas", "UPDATE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::ArtifactCreate => &[("artifacts", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ArtifactUpdate => &[("artifacts", "UPDATE"), ("operation_receipts", "INSERT")],
            Self::AreaCreate if area.is_some() => &[
                ("areas", "INSERT"),
                ("areas", "UPDATE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::AreaCreate => &[("areas", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ProjectCreate => &[("projects", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ProjectSetSlug => &[("projects", "UPDATE"), ("operation_receipts", "INSERT")],
            Self::ProjectAddIssue => add_issue::GRANTS,
            Self::BotRegister => &[("bots", "INSERT"), ("operation_receipts", "INSERT")],
            Self::BotRetire => &[("bots", "UPDATE"), ("operation_receipts", "INSERT")],
        }
    }

    fn is_project(self) -> bool {
        matches!(
            self,
            Self::ProjectCreate | Self::ProjectAddIssue | Self::ProjectSetSlug
        )
    }
}

// Only the CLI can construct routine authority for a new mutation. Deserialization
// is reserved for historical receipts. It never substitutes for a decision file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Routine {
    version: u8,
    pub(super) role: crate::cli::AgentRole,
    workspace_id: String,
    operation: String,
    actor_ref: String,
    request_id: String,
    fingerprint: String,
}

impl Routine {
    pub(super) fn new(
        role: crate::cli::AgentRole,
        kind: Kind,
        workspace: &str,
        actor: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> Self {
        Self {
            version: 2,
            role,
            workspace_id: workspace.into(),
            operation: kind.name().into(),
            actor_ref: actor.into(),
            request_id: request_id.into(),
            fingerprint: fingerprint.into(),
        }
    }

    pub(super) fn authorization_ref(&self) -> &'static str {
        self.role.authorization_ref()
    }

    pub(super) fn verifies(
        &self,
        kind: Kind,
        workspace: &str,
        actor: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> bool {
        let permitted = match kind {
            Kind::ArtifactCreate
            | Kind::ArtifactUpdate
            | Kind::Linked(linked::Operation::LinkArea | linked::Operation::UpdateForIssue) => true,
            Kind::Transition(issue_transition::Operation::Recover) => false,
            Kind::Create
            | Kind::Update
            | Kind::Note
            | Kind::Transition(_)
            | Kind::DependencyAdd
            | Kind::DependencyRemove
            | Kind::SetParent
            | Kind::Linked(linked::Operation::CreateForIssue | linked::Operation::LinkIssue) => {
                self.role.issue_write()
            }
            _ => false,
        };
        permitted
            && self.version == 2
            && self.workspace_id == workspace
            && self.actor_ref == actor
            && self.request_id == request_id
            && self.operation == kind.name()
            && self.fingerprint == fingerprint
            && workflow::valid_ref(actor)
            && is_uuid(request_id)
            && valid_sha256(fingerprint)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Proof<E, S> {
    Reviewed(Box<E>),
    Routine { routine: Routine, scope: S },
}

impl<E, S> Proof<E, S> {
    pub(super) fn reviewed(decision: Decision<E>) -> Result<Self, HiveError> {
        if decision.decision != "allow" {
            return Err(workflow::unverified());
        }
        Ok(Self::Reviewed(Box::new(decision.evidence)))
    }

    pub(super) fn routine(&self) -> Option<&Routine> {
        match self {
            Self::Reviewed(_) => None,
            Self::Routine { routine, .. } => Some(routine),
        }
    }

    pub(super) fn authorization_ref<'a>(
        &'a self,
        reviewed: impl FnOnce(&'a E) -> &'a str,
    ) -> &'a str {
        match self {
            Self::Reviewed(evidence) => reviewed(evidence),
            Self::Routine { routine, .. } => routine.authorization_ref(),
        }
    }
}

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision<E> {
    pub(super) decision: String,
    #[serde(
        bound(deserialize = "E: Deserialize<'de>"),
        deserialize_with = "deserialize_object"
    )]
    pub(super) evidence: E,
}

fn deserialize_object<'de, D: serde::Deserializer<'de>, E: Deserialize<'de>>(
    deserializer: D,
) -> Result<E, D::Error> {
    workflow::parse_json_object(<&serde_json::value::RawValue>::deserialize(deserializer)?)
}

pub(super) fn read_decision<E: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Decision<E>, HiveError> {
    read_workflow_object(path)
}

pub(super) fn read_workflow_object<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<T, HiveError> {
    diagnostics::stage(Stage::Workflow);
    let bytes = read_evidence_bytes(path, workflow::MAX_DECLARATION_BYTES)?;
    workflow::parse_json_object::<_, serde_json::Error>(
        serde_json::from_slice(&bytes).map_err(|_| workflow::unverified())?,
    )
    .map_err(|_| workflow::unverified())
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
            if matches!(
                request.kind,
                Kind::ArtifactCreate
                    | Kind::ArtifactUpdate
                    | Kind::Linked(_)
                    | Kind::AreaCreate
                    | Kind::BotRegister
                    | Kind::BotRetire
                    | Kind::Transition(_)
                    | Kind::SetParent
            ) || request.kind.is_project()
                || request.kind.is_dependency()
            {
                check_fingerprint(&receipt.fingerprint, request.fingerprint, request.kind)?;
            }
            let issue_write = matches!(request.kind, Kind::Create | Kind::Update);
            let read = |snapshot: &Snapshot, row: &HistoricalReceipt| {
                ScopedReceipt::read(
                    snapshot,
                    request.kind,
                    request.request_id,
                    request.area_id,
                    request.record_id,
                    request.actor,
                    row,
                )
            };
            if issue_write && receipt.fingerprint != request.fingerprint {
                // Resolve only the rejection code from the original Issue scope.
                // Never use a prior row to accept a damaged current receipt.
                if receipt.kind == request.kind.name() {
                    let (_, original) =
                        original_for_refusal(snapshot, request.request_id, &receipt)
                            .map_err(|_| workflow::unverified())?;
                    if let Err(error) = read(snapshot, &original)
                        && matches!(error.code, ErrorCode::AuthorityUnverified)
                    {
                        return Err(error);
                    }
                }
                return Err(conflict(request.kind));
            }
            let scoped = read(snapshot, &receipt).map_err(|error| {
                // The current decision and scope were verified above. A
                // matching fingerprint binds the same Area and target.
                if issue_write
                    && receipt.kind == request.kind.name()
                    && receipt.actor_ref == request.actor
                {
                    uncertain()
                } else {
                    error
                }
            })?;
            check_fingerprint(&receipt.fingerprint, request.fingerprint, request.kind)?;
            if let ScopedReceipt::AreaCreate(scoped) = &scoped {
                area_create::check_current_scope(snapshot, scoped)?;
            }
            // Generated IDs come from the receipt. Only a proven historical
            // effect can turn a missing or moved record into a scope denial.
            let current_scope = match &scoped {
                ScopedReceipt::Create(row) => row.check_current_scope(snapshot),
                ScopedReceipt::ArtifactCreate(row) => {
                    artifact_create::check_current_scope(snapshot, row)
                }
                ScopedReceipt::Linked(row) => row.check_current_scope(snapshot),
                _ => Ok(()),
            };
            if let Err(error) = current_scope {
                // A later deletion or move can deny replay even if the current
                // receipt base is corrupt. A substituted ID cannot prove that.
                let (introduced, original) =
                    original_for_refusal(snapshot, request.request_id, &receipt)
                        .map_err(|_| uncertain())?;
                if original.result != receipt.result {
                    return Err(uncertain());
                }
                read(snapshot, &original)
                    .and_then(|row| row.verify(snapshot, &introduced, &original))
                    .map_err(|_| uncertain())?;
                return Err(error);
            }
            let introduced = receipt_introduction(snapshot, request.request_id, &receipt)
                .map_err(|_| uncertain())?;
            let result = scoped
                .verify(snapshot, &introduced, &receipt)
                .map_err(|_| uncertain())?;
            // A fresh role assignment cannot replay a revoked delegation or
            // change the original role. Legacy decisions keep their own checks.
            let stored: Value =
                serde_json::from_str(&receipt.workflow_evidence).map_err(|_| uncertain())?;
            if stored.get("routine") != mutation.routine().map(|binding| json!(binding)).as_ref() {
                return Err(workflow::unverified());
            }
            mutation.verify_replay_decision(snapshot, &receipt.base_commit)?;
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
                "scope": scope,
            }),
            data: json!({
                "request_id": request.request_id, "kind": request.kind.name(), "outcome": outcome,
                "base_commit": base, "confirmed_commit": introduced, "result": result,
            }),
        })
    })
    .map_err(|error| {
        if matches!(request.kind, Kind::Note) && matches!(error.code, ErrorCode::CommitUncertain) {
            HiveError::new(
                ErrorCode::CommitUncertain,
                "The pending Issue note outcome could not be established.",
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
         AND TABLE_NAME IN ('issues', 'issue_updates', 'workspace_counters', 'operation_receipts',
                            'artifacts', 'artifact_areas', 'artifact_issues', 'areas', 'projects', 'project_issues', 'issue_dependencies', 'bots', 'issue_claims')",
            (&grantee,),
        )
        .map_err(read_error)?;
    if kind.grants(area).iter().all(|&(table, privilege)| {
        grants
            .iter()
            .any(|row| row.0 == grantee && row.1 == table && row.2 == privilege)
    }) && (!kind.is_dependency()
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

fn confirm(
    snapshot: &mut Snapshot,
    marker: &Pending,
) -> Result<Option<(String, VerifiedReceipt)>, HiveError> {
    let head = snapshot.commit.clone();
    require_clean(&mut snapshot.connection, &head)?;
    let Some(receipt) = receipt_at(snapshot, &marker.request_id, &head, None)? else {
        return Ok(None);
    };
    if receipt.base_commit != marker.base_commit
        || receipt.fingerprint != marker.fingerprint
        || receipt_digest(&receipt) != marker.receipt_digest
    {
        return Err(uncertain());
    }
    let kind = marker.operation()?;
    let scoped = ScopedReceipt::read(
        snapshot,
        kind,
        &marker.request_id,
        marker.area_scope(kind),
        marker.record_id(kind),
        &receipt.actor_ref,
        &receipt,
    )?;
    let introduced = receipt_introduction(snapshot, &marker.request_id, &receipt)?;
    if introduced != head {
        return Err(uncertain());
    }
    let result = scoped.verify(snapshot, &introduced, &receipt)?;
    require_clean(&mut snapshot.connection, &head)?;
    Ok(Some((introduced, result)))
}

/// Check stored decisions at their original commit times. This grants no
/// present-day authorization and requires no current delegation or Claim.
pub(crate) fn verify_transfer_receipts(
    snapshot: &mut Snapshot,
    revision: &str,
    expected: usize,
) -> Result<(), HiveError> {
    if snapshot.commit != revision {
        return Err(uncertain());
    }
    require_clean(&mut snapshot.connection, revision)?;
    let requests: Vec<String> =
        snapshot.records("operation_receipts", "request_id", "request_id")?;
    if requests.len() != expected {
        return Err(uncertain());
    }
    for request in requests {
        let receipt = receipt_at(snapshot, &request, revision, None)?.ok_or_else(uncertain)?;
        let introduced = receipt_introduction(snapshot, &request, &receipt)?;
        if receipt.kind == super::directive_receipt::KIND {
            super::context::verify_activation_history(snapshot, &request, &receipt, &introduced)?;
            continue;
        }
        let kind: Kind =
            serde_json::from_value(Value::String(receipt.kind.clone())).map_err(|_| uncertain())?;
        let result: Value = receipt.decode_result()?;
        // The stored result supplies routing IDs only. ScopedReceipt decodes
        // the original bytes again with the operation's strict typed schema,
        // then verifies evidence, fingerprints and both sides of the change.
        let (area, record) = match kind {
            Kind::AreaCreate => (&result["parent_id"], &result["area_id"]),
            Kind::ProjectAddIssue => (&result["membership"]["area_id"], &result["project_id"]),
            Kind::ProjectCreate | Kind::ProjectSetSlug => (&Value::Null, &result["project_id"]),
            Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => {
                (&result["area_id"], &result["artifact_id"])
            }
            Kind::BotRegister | Kind::BotRetire => (&Value::Null, &result["bot_id"]),
            Kind::SetParent => (&result["issue"]["area_id"], &result["issue"]["issue_id"]),
            Kind::Create
            | Kind::Note
            | Kind::Update
            | Kind::DependencyAdd
            | Kind::DependencyRemove
            | Kind::Transition(_) => (&result["area_id"], &result["issue_id"]),
        };
        let id = record
            .as_str()
            .filter(|id| is_uuid_v7(id))
            .ok_or_else(uncertain)?;
        if !area.is_null() && !area.as_str().is_some_and(is_uuid_v7) {
            return Err(uncertain());
        }
        let scoped = ScopedReceipt::read(
            snapshot,
            kind,
            &request,
            area.as_str(),
            Some(id),
            &receipt.actor_ref,
            &receipt,
        )?;
        if let ScopedReceipt::Note(note) = scoped {
            // Historical v1 notes can omit the Claim. Use the operation
            // inspector's original scope and effect checks for these records.
            issue_note_receipt::verify_effect(snapshot, &introduced, &receipt, &note, None)?;
        } else {
            scoped.verify(snapshot, &introduced, &receipt)?;
        }
    }
    require_clean(&mut snapshot.connection, revision)
}

pub(super) struct VerifiedReceipt {
    pub(super) result: Value,
    pub(super) scope: Value,
}

pub(super) struct PlanningInspection<'a> {
    pub(super) kind: Kind,
    pub(super) request: &'a str,
    pub(super) actor: &'a str,
    pub(super) area: Option<&'a str>,
    pub(super) project: Option<&'a str>,
    pub(super) issue: Option<&'a str>,
    pub(super) fingerprint: Option<&'a str>,
}

impl PlanningInspection<'_> {
    pub(super) fn inspect(
        &self,
        snapshot: &mut Snapshot,
        pending: bool,
    ) -> Result<DoltSuccess, HiveError> {
        let commit = snapshot.commit.clone();
        let Some(receipt) =
            receipt_at(snapshot, self.request, &commit, None).map_err(|_| uncertain())?
        else {
            if pending || has_receipt_history(snapshot, self.request).map_err(|_| uncertain())? {
                return Err(uncertain());
            }
            return Err(HiveError::new(
                ErrorCode::NotFound,
                "The request is absent from the verified committed snapshot.",
            ));
        };
        if receipt.kind != self.kind.name() || receipt.actor_ref != self.actor {
            return Err(workflow::unverified());
        }
        if let Some(expected) = self.fingerprint {
            check_fingerprint(&receipt.fingerprint, expected, self.kind)?;
        }
        let scoped = ScopedReceipt::read(
            snapshot,
            self.kind,
            self.request,
            self.area,
            self.project,
            self.actor,
            &receipt,
        )?;
        if let ScopedReceipt::AreaCreate(area) = &scoped {
            area_create::check_current_scope(snapshot, area)?;
        }
        let introduced =
            receipt_introduction(snapshot, self.request, &receipt).map_err(|_| uncertain())?;
        let verified = scoped
            .verify(snapshot, &introduced, &receipt)
            .map_err(|_| uncertain())?;
        if self.issue.is_some() && verified.scope["issue_id"].as_str() != self.issue {
            return Err(workflow::unverified());
        }
        Ok(DoltSuccess {
            context: json!({
                "workspace_id": snapshot.workspace_id,
                "db_commit": commit,
                "scope": verified.scope,
            }),
            data: json!({
                "request_id": self.request,
                "kind": receipt.kind,
                "outcome": "confirmed",
                "base_commit": receipt.base_commit,
                "confirmed_commit": introduced,
                "runtime_pending": pending,
                "result": verified.result,
            }),
        })
    }
}

enum ScopedReceipt {
    Note(Box<issue_note_receipt::ScopedNote>),
    Create(issue_create::CreateResult),
    Update(Box<issue_update::ScopedUpdate>),
    Linked(Box<linked::Receipt>),
    ArtifactCreate(artifact_create::ScopedCreate),
    ArtifactUpdate(artifact_update::ScopedUpdate),
    AreaCreate(area_create::ScopedCreate),
    Project(Box<planning::ScopedProject>),
    ProjectAddIssue(Box<add_issue::ScopedMembership>),
    Dependency(Box<issue_dependency::ScopedDependency>),
    BotRegister(bot_register::RegisterResult),
    BotRetire(bot_retire::RetireResult),
    Transition(Box<issue_transition::Record>),
    Parent(Box<issue_parent::ScopedParent>),
}

impl ScopedReceipt {
    fn read(
        snapshot: &Snapshot,
        kind: Kind,
        request: &str,
        area: Option<&str>,
        record: Option<&str>,
        actor: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<Self, HiveError> {
        match kind {
            Kind::Transition(operation) => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                issue_transition::check_scope(
                    snapshot,
                    operation,
                    request,
                    area.ok_or_else(uncertain)?,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(|record| Self::Transition(Box::new(record)))
            }
            Kind::Note => issue_note_receipt::check_scope(
                snapshot,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|note| Self::Note(Box::new(note))),
            Kind::Update => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                issue_update::check_scope(
                    snapshot,
                    request,
                    area.ok_or_else(uncertain)?,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(|update| Self::Update(Box::new(update)))
            }
            Kind::Create => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                issue_create::check_scope(
                    snapshot,
                    request,
                    area.ok_or_else(uncertain)?,
                    record,
                    actor,
                    receipt,
                )
                .map(Self::Create)
            }
            Kind::DependencyAdd | Kind::DependencyRemove => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                issue_dependency::check_receipt(
                    snapshot,
                    kind,
                    request,
                    area.ok_or_else(uncertain)?,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(|dependency| Self::Dependency(Box::new(dependency)))
                .map_err(|_| uncertain())
            }
            Kind::SetParent => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                issue_parent::check_receipt(
                    snapshot,
                    request,
                    area.ok_or_else(uncertain)?,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(|parent| Self::Parent(Box::new(parent)))
                .map_err(|_| uncertain())
            }
            Kind::Linked(op) => {
                if receipt.kind != op.name() {
                    return Err(conflict(kind));
                }
                linked::check_receipt(snapshot, op, request, area, record, actor, receipt)
                    .map(|row| Self::Linked(Box::new(row)))
            }
            Kind::ArtifactCreate => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                artifact_create::check_scope(snapshot, request, area, record, actor, receipt)
                    .map(Self::ArtifactCreate)
            }
            Kind::ArtifactUpdate => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                artifact_update::check_scope(
                    snapshot,
                    request,
                    area,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(Self::ArtifactUpdate)
            }
            Kind::AreaCreate => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                area_create::check_scope(snapshot, request, area, record, actor, receipt)
                    .map(Self::AreaCreate)
            }
            Kind::ProjectCreate | Kind::ProjectSetSlug => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                planning::check_scope(snapshot, kind, request, area, record, actor, receipt)
                    .map(|scoped| Self::Project(Box::new(scoped)))
            }
            Kind::ProjectAddIssue => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                add_issue::check_receipt(snapshot, request, area, record, actor, receipt)
                    .map(|scoped| Self::ProjectAddIssue(Box::new(scoped)))
            }
            Kind::BotRegister => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                bot_register::check_scope(snapshot, request, record, actor, receipt)
                    .map(Self::BotRegister)
            }
            Kind::BotRetire => {
                if receipt.kind != kind.name() {
                    return Err(conflict(kind));
                }
                bot_retire::check_scope(
                    snapshot,
                    request,
                    record.ok_or_else(uncertain)?,
                    actor,
                    receipt,
                )
                .map(Self::BotRetire)
            }
        }
    }

    fn verify(
        self,
        snapshot: &mut Snapshot,
        commit: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<VerifiedReceipt, HiveError> {
        match self {
            Self::Note(note) => note.verify_write_effect(snapshot, commit, receipt),
            Self::Update(update) => update.verify_write_effect(snapshot, commit, receipt),
            Self::Dependency(dependency) => dependency.verify_effect(snapshot, commit, receipt),
            Self::Transition(record) => record.verify_write_effect(snapshot, commit, receipt),
            Self::Parent(parent) => parent.verify_effect(snapshot, commit, receipt),
            Self::Linked(row) => row.verify(snapshot, commit, receipt),
            Self::ArtifactCreate(scoped) => {
                artifact_create::verify_effect(snapshot, commit, receipt, &scoped)
            }
            Self::ArtifactUpdate(scoped) => {
                artifact_update::verify_effect(snapshot, commit, receipt, &scoped)
            }
            Self::AreaCreate(scoped) => {
                area_create::verify_effect(snapshot, commit, receipt, &scoped)
            }
            Self::Project(scoped) => planning::verify_effect(snapshot, commit, receipt, *scoped),
            Self::ProjectAddIssue(scoped) => scoped.verify_effect(snapshot, commit, receipt),
            Self::BotRegister(result) => {
                bot_register::verify_effect(snapshot, commit, receipt, &result)
            }
            Self::Create(result) => result.verify_write_effect(snapshot, commit, receipt),
            Self::BotRetire(result) => {
                bot_retire::verify_effect(snapshot, commit, receipt, &result)
            }
        }
    }
}

fn check_fingerprint(actual: &str, expected: &str, kind: Kind) -> Result<(), HiveError> {
    if actual == expected {
        Ok(())
    } else {
        Err(conflict(kind))
    }
}

fn conflict(kind: Kind) -> HiveError {
    HiveError::new(
        ErrorCode::RequestConflict,
        format!("The request UUID is bound to a different {}.", kind.label()),
    )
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

fn receipt_digest(receipt: &HistoricalReceipt) -> String {
    digest(
        json!([
            receipt.kind,
            receipt.actor_ref,
            receipt.fingerprint,
            receipt.authorization_ref,
            receipt.base_commit,
            receipt.created_at,
            receipt.workflow_evidence,
            receipt.result,
        ])
        .to_string()
        .as_bytes(),
    )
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

pub(super) fn valid_revision(revision: &str) -> bool {
    revision.chars().count() <= 36 && workflow::valid_ref(revision)
}

pub(super) fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.chars().count() <= 255 && !title.chars().any(char::is_control)
}
