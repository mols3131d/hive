//! Bind routine authority and explicit decisions to typed writes.

use serde::{Deserialize, Serialize};
use std::path::Path;

use super::Kind;
use crate::diagnostics::{self, Stage};
use crate::dolt::{
    artifact::linked, context_evidence::read_evidence_bytes, is_uuid, issue,
    receipt_history::valid_sha256, workflow,
};
use crate::error::HiveError;

// Only the CLI can construct routine authority for a new mutation. Deserialization
// is reserved for historical receipts. It never substitutes for a decision file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Routine {
    version: u8,
    pub(in crate::dolt) role: crate::cli::AgentRole,
    workspace_id: String,
    operation: String,
    actor_ref: String,
    request_id: String,
    fingerprint: String,
}

impl Routine {
    pub(in crate::dolt) fn new(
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

    pub(in crate::dolt) fn authorization_ref(&self) -> &'static str {
        self.role.authorization_ref()
    }

    pub(in crate::dolt) fn verifies(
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
            Kind::Transition(issue::transition::Operation::Recover) => false,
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
pub(in crate::dolt) enum Proof<E, S> {
    Reviewed(Box<E>),
    Routine { routine: Routine, scope: S },
}

impl<E, S> Proof<E, S> {
    pub(in crate::dolt) fn reviewed(decision: Decision<E>) -> Result<Self, HiveError> {
        if decision.decision != "allow" {
            return Err(workflow::unverified());
        }
        Ok(Self::Reviewed(Box::new(decision.evidence)))
    }

    pub(in crate::dolt) fn routine(&self) -> Option<&Routine> {
        match self {
            Self::Reviewed(_) => None,
            Self::Routine { routine, .. } => Some(routine),
        }
    }

    pub(in crate::dolt) fn authorization_ref<'a>(
        &'a self,
        reviewed: impl FnOnce(&'a E) -> &'a str,
    ) -> &'a str {
        match self {
            Self::Reviewed(evidence) => reviewed(evidence),
            Self::Routine { routine, .. } => routine.authorization_ref(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Decision<E> {
    pub(in crate::dolt) decision: String,
    #[serde(
        bound(deserialize = "E: Deserialize<'de>"),
        deserialize_with = "deserialize_object"
    )]
    pub(in crate::dolt) evidence: E,
}

fn deserialize_object<'de, D: serde::Deserializer<'de>, E: Deserialize<'de>>(
    deserializer: D,
) -> Result<E, D::Error> {
    workflow::parse_json_object(<&serde_json::value::RawValue>::deserialize(deserializer)?)
}

pub(in crate::dolt) fn read_decision<E: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<Decision<E>, HiveError> {
    read_workflow_object(path)
}

pub(in crate::dolt) fn read_workflow_object<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<T, HiveError> {
    diagnostics::stage(Stage::Workflow);
    let bytes = read_evidence_bytes(path, workflow::MAX_DECLARATION_BYTES)?;
    workflow::parse_json_object::<_, serde_json::Error>(
        serde_json::from_slice(&bytes).map_err(|_| workflow::unverified())?,
    )
    .map_err(|_| workflow::unverified())
}
