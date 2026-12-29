//! Bind routine authority and explicit decisions to typed writes.

mod input;

use serde::{Deserialize, Serialize};
use std::path::Path;

use super::Kind;
use crate::cli::Caller;
use crate::diagnostics::{self, Stage};
use crate::dolt::{
    artifact::linked, context_evidence::read_evidence_bytes, is_uuid, issue,
    receipt_history::valid_sha256, workflow,
};
use crate::error::HiveError;

// Role-bearing v2 receipts are history only. Keep the original spelling
// when re-encoding a transition to verify its exact committed bytes.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(in crate::dolt) enum LegacyRole {
    Queen,
    Overlord,
    Drone,
    Operator,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(in crate::dolt) enum Attribution {
    Caller(Caller),
    Role(LegacyRole),
}

impl Attribution {
    pub(in crate::dolt) fn authorization_ref(self) -> &'static str {
        match self {
            Self::Caller(Caller::Agent) => "routine:agent",
            Self::Caller(Caller::Operator) | Self::Role(LegacyRole::Operator) => "routine:operator",
            Self::Role(LegacyRole::Queen) => "routine:queen",
            Self::Role(LegacyRole::Overlord) => "routine:overlord",
            Self::Role(LegacyRole::Drone) => "routine:drone",
        }
    }

    fn permits(self, version: u8, kind: Kind) -> bool {
        let issue_write = match (version, self) {
            (3, Self::Caller(Caller::Agent))
            | (2, Self::Role(LegacyRole::Queen | LegacyRole::Overlord)) => true,
            (2, Self::Role(LegacyRole::Drone)) => false,
            _ => return false,
        };
        match kind {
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
                issue_write
            }
            _ => false,
        }
    }
}

// Only the CLI can construct routine authority for a new mutation. Deserialization
// is reserved for historical receipts. It never substitutes for a decision file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Routine {
    pub(in crate::dolt) version: u8,
    #[serde(flatten)]
    pub(in crate::dolt) attribution: Attribution,
    workspace_id: String,
    operation: String,
    actor_ref: String,
    request_id: String,
    fingerprint: String,
}

impl Routine {
    pub(in crate::dolt) fn new(
        kind: Kind,
        workspace: &str,
        actor: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> Self {
        Self {
            version: 3,
            attribution: Attribution::Caller(Caller::Agent),
            workspace_id: workspace.into(),
            operation: kind.name().into(),
            actor_ref: actor.into(),
            request_id: request_id.into(),
            fingerprint: fingerprint.into(),
        }
    }

    pub(in crate::dolt) fn authorization_ref(&self) -> &'static str {
        self.attribution.authorization_ref()
    }

    // Compare only after the historical proof, scope and effect are verified.
    // New calls cannot supply a historical identity or replay a non-routine grant.
    pub(super) fn matches_request(&self, current: &Self) -> bool {
        self.workspace_id == current.workspace_id
            && self.operation == current.operation
            && self.actor_ref == current.actor_ref
            && self.request_id == current.request_id
            && self.fingerprint == current.fingerprint
    }

    pub(in crate::dolt) fn verifies(
        &self,
        kind: Kind,
        workspace: &str,
        actor: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> bool {
        self.attribution.permits(self.version, kind)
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
    input::decode(read_workflow_object(path)?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replay_preserves_the_verified_request_across_receipt_versions() {
        let request = "01900000-0000-7000-8000-000000000001";
        let fingerprint = "a".repeat(64);
        let current = Routine::new(Kind::Create, "workspace", "planner", request, &fingerprint);
        let valid = |proof: &Routine| {
            proof.verifies(Kind::Create, "workspace", "planner", request, &fingerprint)
        };
        assert!(valid(&current));
        let mut stored = json!(current);
        stored["role"] = json!("overlord");
        assert!(serde_json::from_value::<Routine>(stored.clone()).is_err());
        stored.as_object_mut().unwrap().remove("caller");
        assert!(!valid(&serde_json::from_value(stored.clone()).unwrap()));
        stored["version"] = json!(2);
        let old: Routine = serde_json::from_value(stored).unwrap();
        assert!(valid(&old));
        assert_eq!(old.authorization_ref(), "routine:overlord");
        assert!(old.matches_request(&current));
        for field in [
            "workspace_id",
            "actor_ref",
            "operation",
            "request_id",
            "fingerprint",
        ] {
            let mut altered = json!(current);
            altered[field] = json!("changed");
            assert!(
                !old.matches_request(&serde_json::from_value(altered).unwrap()),
                "{field}"
            );
        }
    }
}
