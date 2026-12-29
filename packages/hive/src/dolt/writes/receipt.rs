//! Recover and inspect typed receipts at their original committed effects.

use super::{Kind, Mutation, Pending, WriteIdentity, digest, require_clean};
use crate::dolt::{
    DoltSuccess, Snapshot,
    area::create as area_create,
    artifact::{create as artifact_create, linked, update as artifact_update},
    bot::{register as bot_register, retire as bot_retire},
    issue,
    project::planning::{self, add_issue},
    receipt_history::{
        HistoricalReceipt, has_receipt_history, original_for_refusal, receipt_at,
        receipt_introduction,
    },
    workflow,
};
use crate::error::{ErrorCode, HiveError, pending_commit_uncertain as uncertain};
use serde_json::{Value, json};

/// Check the original decision and scope before the caller rechecks the live runtime.
pub(super) fn replay(
    snapshot: &mut Snapshot,
    mutation: &impl Mutation,
    request: &WriteIdentity<'_>,
    receipt: &HistoricalReceipt,
) -> Result<(String, VerifiedReceipt), HiveError> {
    let issue_write = matches!(request.kind, Kind::Create | Kind::Update);
    // Issue creation, updates and notes need the receipt scope to classify conflicts.
    if !issue_write && !matches!(request.kind, Kind::Note) {
        check_fingerprint(&receipt.fingerprint, request.fingerprint, request.kind)?;
    }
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
            let (_, original) = original_for_refusal(snapshot, request.request_id, receipt)
                .map_err(|_| workflow::unverified())?;
            if let Err(error) = read(snapshot, &original)
                && matches!(error.code, ErrorCode::AuthorityUnverified)
            {
                return Err(error);
            }
        }
        return Err(conflict(request.kind));
    }
    let scoped = read(snapshot, receipt).map_err(|error| {
        // The current decision and scope were verified above. A
        // matching fingerprint binds the same Area and target.
        if issue_write && receipt.kind == request.kind.name() && receipt.actor_ref == request.actor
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
        ScopedReceipt::ArtifactCreate(row) => artifact_create::check_current_scope(snapshot, row),
        ScopedReceipt::Linked(row) => row.check_current_scope(snapshot),
        _ => Ok(()),
    };
    if let Err(error) = current_scope {
        // A later deletion or move can deny replay even if the current
        // receipt base is corrupt. A substituted ID cannot prove that.
        let (introduced, original) =
            original_for_refusal(snapshot, request.request_id, receipt).map_err(|_| uncertain())?;
        if original.result != receipt.result {
            return Err(uncertain());
        }
        read(snapshot, &original)
            .and_then(|row| row.verify(snapshot, &introduced, &original))
            .map_err(|_| uncertain())?;
        return Err(error);
    }
    let introduced =
        receipt_introduction(snapshot, request.request_id, receipt).map_err(|_| uncertain())?;
    let result = scoped
        .verify(snapshot, &introduced, receipt)
        .map_err(|_| uncertain())?;
    // An agent can retry its own verified v2 routine request. A routine
    // retry must never stand in for a reviewed decision or delegation.
    let stored: Value =
        serde_json::from_str(&receipt.workflow_evidence).map_err(|_| uncertain())?;
    match (stored.get("routine"), mutation.routine()) {
        (None, None) => {}
        (Some(original), Some(current)) => {
            let original: super::Routine =
                serde_json::from_value(original.clone()).map_err(|_| uncertain())?;
            if !original.matches_request(current) {
                return Err(workflow::unverified());
            }
        }
        _ => return Err(workflow::unverified()),
    }
    mutation.verify_replay_decision(snapshot, &receipt.base_commit)?;
    Ok((introduced, result))
}

pub(super) fn confirm(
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

pub(in crate::dolt) struct VerifiedReceipt {
    pub(in crate::dolt) result: Value,
    pub(in crate::dolt) scope: Value,
}

pub(in crate::dolt) struct PlanningInspection<'a> {
    pub(in crate::dolt) kind: Kind,
    pub(in crate::dolt) request: &'a str,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) area: Option<&'a str>,
    pub(in crate::dolt) project: Option<&'a str>,
    pub(in crate::dolt) issue: Option<&'a str>,
    pub(in crate::dolt) fingerprint: Option<&'a str>,
}

impl PlanningInspection<'_> {
    pub(in crate::dolt) fn inspect(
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
                "scope": super::public::fields(verified.scope),
            }),
            data: json!({
                "request_id": self.request,
                "kind": super::public::operation(&receipt.kind),
                "outcome": "confirmed",
                "base_commit": receipt.base_commit,
                "confirmed_commit": introduced,
                "runtime_pending": pending,
                "result": super::public::fields(verified.result),
            }),
        })
    }
}

pub(super) enum ScopedReceipt {
    Note(Box<issue::note::ScopedNote>),
    Create(issue::create::CreateResult),
    Update(Box<issue::update::ScopedUpdate>),
    Linked(Box<linked::Receipt>),
    ArtifactCreate(artifact_create::ScopedCreate),
    ArtifactUpdate(artifact_update::ScopedUpdate),
    AreaCreate(area_create::ScopedCreate),
    Project(Box<planning::ScopedProject>),
    ProjectAddIssue(Box<add_issue::ScopedMembership>),
    Dependency(Box<issue::dependency::ScopedDependency>),
    BotRegister(bot_register::RegisterResult),
    BotRetire(bot_retire::RetireResult),
    Transition(Box<issue::transition::Record>),
    Parent(Box<issue::parent::ScopedParent>),
}

impl ScopedReceipt {
    pub(super) fn read(
        snapshot: &Snapshot,
        kind: Kind,
        request: &str,
        area: Option<&str>,
        record: Option<&str>,
        actor: &str,
        receipt: &HistoricalReceipt,
    ) -> Result<Self, HiveError> {
        // Issue notes classify a mismatched kind together with actor and scope
        // as unverified authority. All other operations report a request conflict.
        if !matches!(kind, Kind::Note) && receipt.kind != kind.name() {
            return Err(conflict(kind));
        }
        match kind {
            Kind::Transition(operation) => issue::transition::check_scope(
                snapshot,
                operation,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|record| Self::Transition(Box::new(record))),
            Kind::Note => issue::note::check_scope(
                snapshot,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|note| Self::Note(Box::new(note))),
            Kind::Update => issue::update::check_scope(
                snapshot,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|update| Self::Update(Box::new(update))),
            Kind::Create => issue::create::check_scope(
                snapshot,
                request,
                area.ok_or_else(uncertain)?,
                record,
                actor,
                receipt,
            )
            .map(Self::Create),
            Kind::DependencyAdd | Kind::DependencyRemove => issue::dependency::check_receipt(
                snapshot,
                kind,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|dependency| Self::Dependency(Box::new(dependency)))
            .map_err(|_| uncertain()),
            Kind::SetParent => issue::parent::check_receipt(
                snapshot,
                request,
                area.ok_or_else(uncertain)?,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(|parent| Self::Parent(Box::new(parent)))
            .map_err(|_| uncertain()),
            Kind::Linked(op) => {
                linked::check_receipt(snapshot, op, request, area, record, actor, receipt)
                    .map(|row| Self::Linked(Box::new(row)))
            }
            Kind::ArtifactCreate => {
                artifact_create::check_scope(snapshot, request, area, record, actor, receipt)
                    .map(Self::ArtifactCreate)
            }
            Kind::ArtifactUpdate => artifact_update::check_scope(
                snapshot,
                request,
                area,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(Self::ArtifactUpdate),
            Kind::AreaCreate => {
                area_create::check_scope(snapshot, request, area, record, actor, receipt)
                    .map(Self::AreaCreate)
            }
            Kind::ProjectCreate | Kind::ProjectSetSlug => {
                planning::check_scope(snapshot, kind, request, area, record, actor, receipt)
                    .map(|scoped| Self::Project(Box::new(scoped)))
            }
            Kind::ProjectAddIssue => {
                add_issue::check_receipt(snapshot, request, area, record, actor, receipt)
                    .map(|scoped| Self::ProjectAddIssue(Box::new(scoped)))
            }
            Kind::BotRegister => {
                bot_register::check_scope(snapshot, request, record, actor, receipt)
                    .map(Self::BotRegister)
            }
            Kind::BotRetire => bot_retire::check_scope(
                snapshot,
                request,
                record.ok_or_else(uncertain)?,
                actor,
                receipt,
            )
            .map(Self::BotRetire),
        }
    }

    pub(super) fn verify(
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

pub(super) fn receipt_digest(receipt: &HistoricalReceipt) -> String {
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
