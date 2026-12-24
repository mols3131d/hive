//! One envelope for backup, restore and sync. Readers retain the raw
//! conversation section until the operation selects it for verification.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::config_git::is_full_lowercase_oid;
use crate::dolt::{
    DOLT_VERSION, conversation_archive, is_commit_hash, is_uuid, supported_storage_schema,
};
use crate::error::HiveError;
use crate::workspace::config::Candidate;

use super::{DigestEntry, MAX_FILES, unverified};

const CONSISTENCY_STATE: &str = "verified_stopped_committed";
const BASE_FORMAT: u32 = 1;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, bound(deserialize = "C: Deserialize<'de>"))]
pub(crate) struct Manifest<C = Box<RawValue>> {
    format_version: u32,
    pub(crate) workspace_id: String,
    pub(crate) storage_schema_version: u32,
    dolt_version: String,
    pub(crate) dolt_commit: String,
    pub(crate) asset_git_commit: String,
    pub(crate) policy_revision: String,
    created_at_unix_seconds: u64,
    consistency_state: String,
    pub(crate) conversations_included: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    conversations: Option<C>,
    pub(crate) files: Vec<DigestEntry>,
}

// An explicit null is not an omitted section.
fn present<'de, D: Deserializer<'de>, C: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<C>, D::Error> {
    C::deserialize(deserializer).map(Some)
}

impl Manifest<conversation_archive::Conversations> {
    pub(super) fn capture(
        workspace: &Candidate,
        revision: &str,
        asset_revision: &str,
        conversations: Option<conversation_archive::Conversations>,
        files: Vec<DigestEntry>,
    ) -> Result<Self, HiveError> {
        Ok(Self {
            format_version: if conversations.is_some() {
                conversation_archive::FORMAT_VERSION
            } else {
                BASE_FORMAT
            },
            workspace_id: workspace.workspace_id().to_owned(),
            storage_schema_version: workspace.storage_schema_version(),
            dolt_version: DOLT_VERSION.to_owned(),
            dolt_commit: revision.to_owned(),
            asset_git_commit: asset_revision.to_owned(),
            policy_revision: workspace.policy_revision().to_owned(),
            created_at_unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| {
                    unverified("The system time cannot be represented in the backup manifest.")
                })?
                .as_secs(),
            consistency_state: CONSISTENCY_STATE.to_owned(),
            conversations_included: conversations.is_some(),
            conversations,
            files,
        })
    }
}

impl Manifest {
    pub(crate) fn decode_conversations(
        &self,
    ) -> serde_json::Result<Option<conversation_archive::Conversations>> {
        self.conversations
            .as_ref()
            .map(|section| serde_json::from_str(section.get()))
            .transpose()
    }

    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let manifest: Self = serde_json::from_slice(bytes).ok()?;
        match (
            manifest.format_version,
            manifest.conversations_included,
            &manifest.conversations,
        ) {
            (BASE_FORMAT, false, None) => {}
            (conversation_archive::FORMAT_VERSION, true, Some(section))
                if section.get().starts_with('{') => {}
            _ => return None,
        }
        if !supported_storage_schema(manifest.storage_schema_version)
            || manifest.dolt_version != DOLT_VERSION
            || manifest.consistency_state != CONSISTENCY_STATE
            || !is_uuid(&manifest.workspace_id)
            || !is_commit_hash(&manifest.dolt_commit)
            || !is_full_lowercase_oid(&manifest.asset_git_commit)
            || manifest.policy_revision.len() != 40
            || !is_full_lowercase_oid(&manifest.policy_revision)
            || manifest.files.len() > MAX_FILES
        {
            return None;
        }
        Some(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn paired() -> Value {
        json!({
            "format_version": 1,
            "workspace_id": "01900000-0000-7000-8000-000000000001",
            "storage_schema_version": 1,
            "dolt_version": DOLT_VERSION,
            "dolt_commit": "a".repeat(32),
            "asset_git_commit": "b".repeat(40),
            "policy_revision": "c".repeat(40),
            "created_at_unix_seconds": 42,
            "consistency_state": "verified_stopped_committed",
            "conversations_included": false,
            "files": []
        })
    }

    fn parse(value: &Value) -> Option<Manifest> {
        Manifest::parse(&serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn envelope_rejects_unknown_duplicate_and_inconsistent_fields() {
        let original = paired();
        let manifest = parse(&original).unwrap();
        assert!(manifest.decode_conversations().unwrap().is_none());
        assert_eq!(serde_json::to_value(manifest).unwrap(), original);
        let duplicate = original
            .to_string()
            .replacen('{', r#"{"format_version":1,"#, 1);
        assert!(Manifest::parse(duplicate.as_bytes()).is_none());
        for (field, value) in [
            ("unknown", json!(1)),
            ("storage_schema_version", json!(3)),
            ("dolt_version", json!("unsupported")),
            ("dolt_commit", json!("z".repeat(32))),
            ("asset_git_commit", json!("A".repeat(40))),
            ("policy_revision", json!("b".repeat(64))),
            ("workspace_id", json!("invalid")),
            ("consistency_state", json!("unverified")),
            ("format_version", json!(2)),
            ("conversations_included", json!(true)),
            ("conversations", Value::Null),
            ("conversations", json!({"files": []})),
        ] {
            let mut invalid = original.clone();
            invalid[field] = value;
            assert!(parse(&invalid).is_none(), "{field}");
        }
    }

    #[test]
    fn conversation_envelope_requires_an_object_but_defers_entry_validation() {
        let mut archive = paired();
        archive["format_version"] = json!(2);
        archive["storage_schema_version"] = json!(2);
        archive["conversations_included"] = json!(true);
        assert!(parse(&archive).is_none());
        for invalid in [Value::Null, json!([])] {
            archive["conversations"] = invalid;
            assert!(parse(&archive).is_none());
        }
        archive["conversations"] = json!({"files":"malformed"});
        assert!(parse(&archive).unwrap().decode_conversations().is_err());
        archive["conversations"] = json!({"files":[]});
        let section = parse(&archive)
            .unwrap()
            .decode_conversations()
            .unwrap()
            .unwrap();
        assert!(section.files.is_empty());
    }
}
