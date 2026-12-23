//! Exclusive publication and same-launch reconciliation for typed Dolt writes.

pub(super) mod review;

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
    context_workflow as workflow, is_commit_hash, is_uuid, is_uuid_v7, issue_create,
    issue_dependency, issue_note_receipt, issue_parent, issue_transition, issue_update,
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

// Version 1 has no kind field and always denotes a holder-scoped Issue note. Version 2
// carries an Issue kind. Version 3 carries an Artifact ID and optional Area.
// Version 4 carries a typed transition or the Area, Project or Bot identifiers.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pending {
    version: u8,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_kind"
    )]
    kind: Option<Kind>,
    workspace_id: String,
    launch_nonce: String,
    session_id: u64,
    request_id: String,
    base_commit: String,
    fingerprint: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    area_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    issue_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    artifact_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    parent_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    project_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_id"
    )]
    bot_id: Option<String>,
    receipt_digest: String,
}

fn present_kind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Kind>, D::Error> {
    Kind::deserialize(deserializer).map(Some)
}

fn present_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

impl Pending {
    fn from_staged_write(
        request: &WriteIdentity<'_>,
        record_id: String,
        workspace_id: &str,
        launch_nonce: &str,
        session_id: u64,
        base: &str,
        receipt: &HistoricalReceipt,
    ) -> Self {
        let (version, kind) = match request.kind {
            Kind::Note => (1, None),
            kind @ (Kind::Create
            | Kind::Update
            | Kind::DependencyAdd
            | Kind::DependencyRemove
            | Kind::SetParent) => (2, Some(kind)),
            kind @ (Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_)) => {
                (3, Some(kind))
            }
            kind @ (Kind::AreaCreate
            | Kind::ProjectCreate
            | Kind::ProjectAddIssue
            | Kind::ProjectSetSlug
            | Kind::BotRegister
            | Kind::BotRetire) => (4, Some(kind)),
            kind @ Kind::Transition(_) => (4, Some(kind)),
        };
        let area_scope = request.area_id.map(str::to_owned);
        let (area_id, parent_id, issue_id, artifact_id, project_id, bot_id) = match request.kind {
            Kind::AreaCreate => (Some(record_id), area_scope, None, None, None, None),
            Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => {
                (area_scope, None, None, Some(record_id), None, None)
            }
            Kind::ProjectCreate | Kind::ProjectAddIssue | Kind::ProjectSetSlug => {
                (area_scope, None, None, None, Some(record_id), None)
            }
            Kind::BotRegister | Kind::BotRetire => (None, None, None, None, None, Some(record_id)),
            _ => (area_scope, None, Some(record_id), None, None, None),
        };
        Self {
            version,
            kind,
            workspace_id: workspace_id.to_owned(),
            launch_nonce: launch_nonce.to_owned(),
            session_id,
            request_id: request.request_id.to_owned(),
            base_commit: base.to_owned(),
            fingerprint: request.fingerprint.to_owned(),
            area_id,
            parent_id,
            issue_id,
            artifact_id,
            project_id,
            bot_id,
            receipt_digest: receipt_digest(receipt),
        }
    }

    pub(crate) fn read(bytes: &[u8], workspace: &str, nonce: &str) -> Result<Self, HiveError> {
        let marker: Self = workflow::parse_json_object::<_, serde_json::Error>(
            serde_json::from_slice(bytes).map_err(|_| uncertain())?,
        )
        .map_err(|_| uncertain())?;
        marker.validate(workspace, nonce)?;
        Ok(marker)
    }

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

    fn operation(&self) -> Result<Kind, HiveError> {
        match (
            self.version,
            self.kind,
            &self.area_id,
            &self.issue_id,
            &self.artifact_id,
            &self.parent_id,
            &self.project_id,
            &self.bot_id,
        ) {
            (1, None, Some(_), Some(_), None, None, None, None) => Ok(Kind::Note),
            (
                2,
                Some(
                    kind @ (Kind::Create
                    | Kind::Update
                    | Kind::DependencyAdd
                    | Kind::DependencyRemove
                    | Kind::SetParent),
                ),
                Some(_),
                Some(_),
                None,
                None,
                None,
                None,
            ) => Ok(kind),
            (
                3,
                Some(kind @ (Kind::ArtifactCreate | Kind::ArtifactUpdate)),
                _,
                None,
                Some(_),
                None,
                None,
                None,
            ) => Ok(kind),
            (3, Some(kind @ Kind::Linked(_)), Some(_), None, Some(_), None, None, None) => Ok(kind),
            (4, Some(Kind::AreaCreate), Some(area), None, None, parent, None, None)
                if parent.as_ref() != Some(area) =>
            {
                Ok(Kind::AreaCreate)
            }
            (
                4,
                Some(kind @ (Kind::ProjectCreate | Kind::ProjectSetSlug)),
                None,
                None,
                None,
                None,
                Some(_),
                None,
            ) => Ok(kind),
            (4, Some(Kind::ProjectAddIssue), Some(_), None, None, None, Some(_), None) => {
                Ok(Kind::ProjectAddIssue)
            }
            (
                4,
                Some(kind @ (Kind::BotRegister | Kind::BotRetire)),
                None,
                None,
                None,
                None,
                None,
                Some(_),
            ) => Ok(kind),
            (4, Some(kind @ Kind::Transition(_)), Some(_), Some(_), None, None, None, None) => {
                Ok(kind)
            }
            _ => Err(uncertain()),
        }
    }

    fn area_scope(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::AreaCreate => self.parent_id.as_deref(),
            _ => self.area_id.as_deref(),
        }
    }

    fn record_id(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::AreaCreate => self.area_id.as_deref(),
            Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => {
                self.artifact_id.as_deref()
            }
            Kind::ProjectCreate | Kind::ProjectAddIssue | Kind::ProjectSetSlug => {
                self.project_id.as_deref()
            }
            Kind::BotRegister | Kind::BotRetire => self.bot_id.as_deref(),
            _ => self.issue_id.as_deref(),
        }
    }

    fn validate(&self, workspace: &str, nonce: &str) -> Result<(), HiveError> {
        self.operation()?;
        if self.workspace_id != workspace
            || self.launch_nonce != nonce
            || self.session_id == 0
            || !is_uuid(&self.request_id)
            || !is_commit_hash(&self.base_commit)
            || [
                &self.area_id,
                &self.issue_id,
                &self.artifact_id,
                &self.parent_id,
                &self.project_id,
                &self.bot_id,
            ]
            .into_iter()
            .flatten()
            .any(|id| !is_uuid_v7(id))
            || !valid_sha256(&self.fingerprint)
            || !valid_sha256(&self.receipt_digest)
        {
            return Err(uncertain());
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_writes_keep_pending_marker_wire_bytes() {
        let request_id = "01900000-0000-4000-8000-000000000001";
        let area = "01900000-0000-7000-8000-000000000002";
        let record = "01900000-0000-7000-8000-000000000003";
        let issue_ids = format!(r#","area_id":"{area}","issue_id":"{record}""#);
        let artifact_id = format!(r#","artifact_id":"{record}""#);
        let linked_artifact = format!(r#","area_id":"{area}"{artifact_id}"#);
        let root_area = format!(r#","area_id":"{record}""#);
        let child_area = format!(r#"{root_area},"parent_id":"{area}""#);
        let project_id = format!(r#","project_id":"{record}""#);
        let membership = format!(r#","area_id":"{area}"{project_id}"#);
        let bot_id = format!(r#","bot_id":"{record}""#);
        let base = "a".repeat(32);
        let fingerprint = "b".repeat(64);

        for (kind, name, version, scope, ids) in [
            (Kind::Note, "issue.note", 1, Some(area), &issue_ids),
            (Kind::Create, "issue.create", 2, Some(area), &issue_ids),
            (Kind::Update, "issue.update", 2, Some(area), &issue_ids),
            (
                Kind::ArtifactCreate,
                "artifact.create",
                3,
                None,
                &artifact_id,
            ),
            (
                Kind::ArtifactUpdate,
                "artifact.update",
                3,
                Some(area),
                &linked_artifact,
            ),
            (
                Kind::Linked(linked::Operation::CreateForIssue),
                "artifact.create-for-issue",
                3,
                Some(area),
                &linked_artifact,
            ),
            (
                Kind::Linked(linked::Operation::LinkIssue),
                "artifact.link-issue",
                3,
                Some(area),
                &linked_artifact,
            ),
            (
                Kind::Linked(linked::Operation::LinkArea),
                "artifact.link-area",
                3,
                Some(area),
                &linked_artifact,
            ),
            (
                Kind::Linked(linked::Operation::UpdateForIssue),
                "artifact.update-for-issue",
                3,
                Some(area),
                &linked_artifact,
            ),
            (Kind::AreaCreate, "area.create", 4, None, &root_area),
            (Kind::AreaCreate, "area.create", 4, Some(area), &child_area),
            (Kind::ProjectCreate, "project.create", 4, None, &project_id),
            (
                Kind::ProjectSetSlug,
                "project.set-slug",
                4,
                None,
                &project_id,
            ),
            (
                Kind::ProjectAddIssue,
                "project.add-issue",
                4,
                Some(area),
                &membership,
            ),
            (Kind::BotRegister, "bot.register", 4, None, &bot_id),
            (Kind::BotRetire, "bot.retire", 4, None, &bot_id),
            (
                Kind::Transition(issue_transition::Operation::Select),
                "issue.select",
                4,
                Some(area),
                &issue_ids,
            ),
        ] {
            let request = WriteIdentity {
                kind,
                request_id,
                area_id: scope,
                // The marker binds the staged record, even when the request has no record ID.
                record_id: None,
                actor: "actor",
                fingerprint: &fingerprint,
                authorization_ref: "authorization",
            };
            let receipt = HistoricalReceipt {
                kind: name.to_owned(),
                actor_ref: "actor".into(),
                fingerprint: fingerprint.clone(),
                authorization_ref: "authorization".into(),
                base_commit: base.clone(),
                created_at: "2026-01-01T00:00:00.000000Z".into(),
                workflow_evidence: r#"{"proof":1}"#.into(),
                result: r#"{"record":2}"#.into(),
            };
            let receipt_digest = digest(
                format!(
                    r#"["{name}","actor","{fingerprint}","authorization","{base}","2026-01-01T00:00:00.000000Z","{{\"proof\":1}}","{{\"record\":2}}"]"#
                )
                .as_bytes(),
            );
            let wire_kind = if version == 1 {
                String::new()
            } else {
                format!(r#","kind":"{name}""#)
            };
            let expected = format!(
                r#"{{"version":{version}{wire_kind},"workspace_id":"workspace","launch_nonce":"launch","session_id":42,"request_id":"{request_id}","base_commit":"{base}","fingerprint":"{fingerprint}"{ids},"receipt_digest":"{receipt_digest}"}}"#
            );

            let marker = Pending::from_staged_write(
                &request,
                record.to_owned(),
                "workspace",
                "launch",
                42,
                &base,
                &receipt,
            );
            let encoded = encode(&marker, kind).unwrap();
            assert_eq!(encoded, expected, "{name} with scope {scope:?}");
            let decoded = Pending::read(encoded.as_bytes(), "workspace", "launch").unwrap();
            let operation = decoded.operation().unwrap();
            assert_eq!(operation.name(), name);
            assert_eq!(decoded.area_scope(operation), scope);
            assert_eq!(decoded.record_id(operation), Some(record));
        }
    }

    #[test]
    fn pending_marker_versions_keep_the_note_wire_format() {
        let mut value = json!({
            "version": 1,
            "workspace_id": "workspace",
            "launch_nonce": "launch",
            "session_id": 42,
            "request_id": "01900000-0000-7000-8000-000000000001",
            "base_commit": "a".repeat(32),
            "fingerprint": "b".repeat(64),
            "area_id": "01900000-0000-7000-8000-000000000002",
            "issue_id": "01900000-0000-7000-8000-000000000003",
            "receipt_digest": "c".repeat(64),
        });
        let read =
            |value: &Value| Pending::read(value.to_string().as_bytes(), "workspace", "launch");
        let legacy = read(&value).unwrap();
        assert!(matches!(legacy.operation(), Ok(Kind::Note)));
        assert_eq!(json!(legacy), value);

        value["version"] = json!(2);
        assert!(read(&value).is_err());
        value["kind"] = json!("issue.create");
        let create = read(&value).unwrap();
        assert!(matches!(create.operation(), Ok(Kind::Create)));
        assert_eq!(json!(create), value);
        value["kind"] = json!("issue.update");
        let update = read(&value).unwrap();
        assert!(matches!(update.operation(), Ok(Kind::Update)));
        assert_eq!(json!(update), value);
        value["extra"] = json!(true);
        assert!(read(&value).is_err());
        value.as_object_mut().unwrap().remove("extra");
        value["version"] = json!(3);
        assert!(read(&value).is_err());

        value["kind"] = json!("artifact.create");
        let issue_id = value.as_object_mut().unwrap().remove("issue_id").unwrap();
        value["artifact_id"] = issue_id;
        let linked = read(&value).unwrap();
        assert!(matches!(linked.operation(), Ok(Kind::ArtifactCreate)));
        assert_eq!(json!(linked), value);
        let area_id = value.as_object_mut().unwrap().remove("area_id").unwrap();
        let standalone = read(&value).unwrap();
        assert_eq!(json!(standalone), value);
        value["parent_id"] = area_id.clone();
        assert!(read(&value).is_err());
        value.as_object_mut().unwrap().remove("parent_id");
        value["kind"] = json!("artifact.update");
        let standalone = read(&value).unwrap();
        assert!(matches!(standalone.operation(), Ok(Kind::ArtifactUpdate)));
        assert_eq!(
            standalone.record_id(Kind::ArtifactUpdate),
            value["artifact_id"].as_str(),
        );
        assert_eq!(json!(standalone), value);
        value["area_id"] = area_id;
        let linked = read(&value).unwrap();
        assert!(matches!(linked.operation(), Ok(Kind::ArtifactUpdate)));
        assert_eq!(json!(linked), value);
        value["issue_id"] = value["artifact_id"].clone();
        assert!(read(&value).is_err());

        let mut registration = json!(standalone);
        registration["version"] = json!(4);
        registration["kind"] = json!("bot.register");
        let bot_id = registration
            .as_object_mut()
            .unwrap()
            .remove("artifact_id")
            .unwrap();
        registration["bot_id"] = bot_id;
        let registered = read(&registration).unwrap();
        assert!(matches!(registered.operation(), Ok(Kind::BotRegister)));
        assert_eq!(json!(registered), registration);
        registration["area_id"] = value["area_id"].clone();
        assert!(read(&registration).is_err());
        registration.as_object_mut().unwrap().remove("area_id");
        registration["version"] = json!(3);
        assert!(read(&registration).is_err());

        value["version"] = json!(1);
        assert!(read(&value).is_err());
        value["kind"] = Value::Null;
        assert!(read(&value).is_err());
        let mut transition = value.clone();
        transition.as_object_mut().unwrap().remove("artifact_id");
        transition["issue_id"] = json!("01900000-0000-7000-8000-000000000003");
        transition["version"] = json!(4);
        for (name, operation) in [
            ("issue.select", issue_transition::Operation::Select),
            ("issue.claim", issue_transition::Operation::Claim),
            ("issue.release", issue_transition::Operation::Release),
            ("issue.recover", issue_transition::Operation::Recover),
            ("issue.submit", issue_transition::Operation::Submit),
            ("issue.submit-epic", issue_transition::Operation::SubmitEpic),
            (
                "issue.request-changes",
                issue_transition::Operation::RequestChanges,
            ),
            ("issue.accept", issue_transition::Operation::Accept),
            ("issue.cancel", issue_transition::Operation::Cancel),
            ("issue.reopen", issue_transition::Operation::Reopen),
        ] {
            transition["kind"] = json!(name);
            let marker = read(&transition).unwrap();
            assert!(matches!(marker.operation(), Ok(Kind::Transition(kind)) if kind == operation));
            assert_eq!(json!(marker), transition);
        }
        transition["kind"] = json!("issue.unknown-transition");
        assert!(read(&transition).is_err());

        let legacy_bytes = serde_json::to_string(&legacy).unwrap();
        let duplicate = legacy_bytes.replacen(r#""version":1"#, r#""version":1,"version":1"#, 1);
        assert!(Pending::read(duplicate.as_bytes(), "workspace", "launch").is_err());

        let mut project = value;
        project["version"] = json!(4);
        project["project_id"] = project
            .as_object_mut()
            .unwrap()
            .remove("artifact_id")
            .unwrap();
        project.as_object_mut().unwrap().remove("issue_id");
        project["kind"] = json!("project.add-issue");
        let linked = read(&project).unwrap();
        assert!(matches!(linked.operation(), Ok(Kind::ProjectAddIssue)));
        assert_eq!(json!(linked), project);

        project["kind"] = json!("project.create");
        assert!(read(&project).is_err());
        project.as_object_mut().unwrap().remove("area_id");
        let created = read(&project).unwrap();
        assert!(matches!(created.operation(), Ok(Kind::ProjectCreate)));
        assert_eq!(json!(created), project);
        project["version"] = json!(3);
        assert!(read(&project).is_err());

        let mut value = json!(legacy);
        value.as_object_mut().unwrap().remove("issue_id");
        value["version"] = json!(4);
        value["kind"] = json!("area.create");
        let root = read(&value).unwrap();
        assert!(matches!(root.operation(), Ok(Kind::AreaCreate)));
        assert_eq!(json!(root), value);
        value["parent_id"] = json!("01900000-0000-7000-8000-000000000003");
        let child = read(&value).unwrap();
        assert_eq!(json!(child), value);
        value["parent_id"] = value["area_id"].clone();
        assert!(read(&value).is_err());
        value["parent_id"] = Value::Null;
        assert!(read(&value).is_err());
    }
}
