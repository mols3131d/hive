//! Bind a fresh read declaration to one invocation and the exact record.

use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use time::OffsetDateTime;

use super::{MAX_DECLARATION_BYTES, parse_json_object, parse_time, unverified, valid_ref};
use crate::dolt::{is_commit_hash, is_uuid, is_uuid_v7};
use crate::error::{ErrorCode, HiveError};

const MAX_OPERATIONS: usize = 2;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in crate::dolt) enum Operation {
    #[cfg(any(test, target_os = "linux"))]
    InspectOperationReceipt,
    ReadHandoffBody,
    DiscloseArtifactBody,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(in crate::dolt) enum RecordKind {
    #[cfg(any(test, target_os = "linux"))]
    OperationReceipt,
    #[serde(rename = "task_update")]
    IssueUpdate,
    Artifact,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct ExactRecord {
    pub(in crate::dolt) kind: RecordKind,
    pub(in crate::dolt) id: String,
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::dolt) struct Declaration {
    version: u8,
    evidence_id: String,
    revision: String,
    source_ref: String,
    issuer_ref: String,
    workspace_id: String,
    actor_ref: String,
    bot_id: Option<String>,
    pub(in crate::dolt) area_id: String,
    #[serde(rename = "task_id")]
    pub(in crate::dolt) issue_id: String,
    operations: Vec<Operation>,
    #[serde(deserialize_with = "deserialize_record")]
    pub(in crate::dolt) record: ExactRecord,
    invocation_id: String,
    db_commit: String,
    valid_from: String,
    expires_at: String,
    withdrawn: bool,
}

fn deserialize_record<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ExactRecord, D::Error> {
    parse_json_object(<&RawValue>::deserialize(deserializer)?)
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(in crate::dolt) struct Locator<'a> {
    pub(in crate::dolt) evidence_id: &'a str,
    pub(in crate::dolt) revision: &'a str,
    pub(in crate::dolt) source_ref: &'a str,
    pub(in crate::dolt) issuer_ref: &'a str,
}

#[cfg(any(test, target_os = "linux"))]
#[derive(Clone, Copy)]
pub(in crate::dolt) enum CurrentInput<'a> {
    /// A one-invocation declaration supplied through the explicit operator path.
    OperatorRequest(&'a [u8]),
    /// Bytes returned by the current state of the explicitly selected source.
    #[cfg(test)]
    ResolvedSource {
        selected: Locator<'a>,
        bytes: &'a [u8],
    },
}

#[cfg(any(test, target_os = "linux"))]
#[derive(Clone, Copy)]
pub(in crate::dolt) struct Request<'a> {
    pub(in crate::dolt) actor_ref: &'a str,
    pub(in crate::dolt) bot_id: Option<&'a str>,
    pub(in crate::dolt) invocation_id: &'a str,
    pub(in crate::dolt) observed_at: OffsetDateTime,
    pub(in crate::dolt) input: Option<CurrentInput<'a>>,
}

#[cfg(any(test, target_os = "linux"))]
pub(in crate::dolt) struct Expected<'a> {
    pub(in crate::dolt) workspace_id: &'a str,
    pub(in crate::dolt) db_commit: &'a str,
    pub(in crate::dolt) area_id: &'a str,
    pub(in crate::dolt) issue_id: &'a str,
    pub(in crate::dolt) operation: Operation,
    pub(in crate::dolt) record_kind: RecordKind,
    pub(in crate::dolt) record_id: &'a str,
    pub(in crate::dolt) record_revision: &'a str,
}

#[cfg(any(test, target_os = "linux"))]
pub(in crate::dolt) fn verify(
    request: &Request<'_>,
    expected: &Expected<'_>,
) -> Result<(), HiveError> {
    let input = request.input.as_ref().ok_or_else(unverified)?;
    let bytes = match input {
        CurrentInput::OperatorRequest(bytes) => *bytes,
        #[cfg(test)]
        CurrentInput::ResolvedSource { bytes, .. } => *bytes,
    };
    let evidence = Declaration::parse(bytes)?;
    evidence.check_valid_at(request.observed_at)?;
    evidence.check_binding(&CurrentBinding {
        workspace_id: expected.workspace_id,
        actor_ref: request.actor_ref,
        bot_id: request.bot_id,
        invocation_id: request.invocation_id,
    })?;
    #[cfg(test)]
    if let CurrentInput::ResolvedSource {
        selected: locator, ..
    } = input
        && (evidence.evidence_id != locator.evidence_id
            || evidence.revision != locator.revision
            || evidence.source_ref != locator.source_ref
            || evidence.issuer_ref != locator.issuer_ref)
    {
        return Err(unverified());
    }
    if evidence.area_id != expected.area_id
        || evidence.issue_id != expected.issue_id
        || evidence.db_commit != expected.db_commit
        || !evidence.covers(expected.record_kind, expected.operation)
        || evidence.record.id != expected.record_id
        || evidence.record.revision != expected.record_revision
    {
        return Err(HiveError::new(
            ErrorCode::Unauthorized,
            "The current workflow declaration does not cover this exact read.",
        ));
    }
    Ok(())
}

pub(in crate::dolt) struct CurrentBinding<'a> {
    pub(in crate::dolt) workspace_id: &'a str,
    pub(in crate::dolt) actor_ref: &'a str,
    pub(in crate::dolt) bot_id: Option<&'a str>,
    pub(in crate::dolt) invocation_id: &'a str,
}

impl Declaration {
    pub(in crate::dolt) fn parse(bytes: &[u8]) -> Result<Self, HiveError> {
        if bytes.len() > MAX_DECLARATION_BYTES {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The workflow read declaration exceeds 16 KiB.",
            ));
        }
        if bytes
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            != Some(b'{')
        {
            return Err(malformed());
        }
        let evidence: Self = serde_json::from_slice(bytes).map_err(|_| malformed())?;
        let starts = parse_time(&evidence.valid_from).ok_or_else(malformed)?;
        let expires = parse_time(&evidence.expires_at).ok_or_else(malformed)?;
        if evidence.version != 1
            || !is_uuid(&evidence.workspace_id)
            || !is_uuid(&evidence.invocation_id)
            || !is_commit_hash(&evidence.db_commit)
            || !is_uuid_v7(&evidence.area_id)
            || !is_uuid_v7(&evidence.issue_id)
            || !match evidence.record.kind {
                #[cfg(any(test, target_os = "linux"))]
                RecordKind::OperationReceipt => is_uuid(&evidence.record.id),
                _ => is_uuid_v7(&evidence.record.id),
            }
            || evidence.bot_id.as_deref().is_some_and(|id| !is_uuid_v7(id))
            || ![
                &evidence.evidence_id,
                &evidence.revision,
                &evidence.source_ref,
                &evidence.issuer_ref,
                &evidence.actor_ref,
                &evidence.record.revision,
            ]
            .into_iter()
            .all(|value| valid_ref(value))
            || evidence.operations.is_empty()
            || evidence.operations.len() > MAX_OPERATIONS
            || (evidence.operations.len() == 2 && evidence.operations[0] == evidence.operations[1])
            || starts >= expires
        {
            return Err(malformed());
        }

        Ok(evidence)
    }

    pub(in crate::dolt) fn check_valid_at(
        &self,
        observed_at: OffsetDateTime,
    ) -> Result<(), HiveError> {
        let starts = parse_time(&self.valid_from).ok_or_else(malformed)?;
        let expires = parse_time(&self.expires_at).ok_or_else(malformed)?;
        if self.withdrawn || observed_at < starts || observed_at >= expires {
            return Err(unverified());
        }
        Ok(())
    }

    pub(in crate::dolt) fn check_binding(
        &self,
        request: &CurrentBinding<'_>,
    ) -> Result<(), HiveError> {
        if self.workspace_id != request.workspace_id
            || self.actor_ref != request.actor_ref
            || self.bot_id.as_deref() != request.bot_id
            || self.invocation_id != request.invocation_id
        {
            return Err(HiveError::new(
                ErrorCode::Unauthorized,
                "The current workflow declaration does not match the requested workspace, actor, Bot, or invocation.",
            ));
        }
        Ok(())
    }

    pub(in crate::dolt) fn covers(&self, kind: RecordKind, operation: Operation) -> bool {
        self.record.kind == kind && self.operations.contains(&operation)
    }
}

fn malformed() -> HiveError {
    HiveError::new(
        ErrorCode::InvalidArgument,
        "The workflow read declaration is malformed.",
    )
}
