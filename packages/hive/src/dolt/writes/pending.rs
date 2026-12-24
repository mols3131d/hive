//! Durable marker wire format. Keep field order stable across restarts.

use serde::{Deserialize, Serialize};

use super::{
    HistoricalReceipt, HiveError, Kind, WriteIdentity, is_uuid, receipt_digest, uncertain,
    valid_sha256, workflow,
};
use crate::dolt::{is_commit_hash, is_uuid_v7};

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
    pub(super) session_id: u64,
    pub(super) request_id: String,
    pub(super) base_commit: String,
    pub(super) fingerprint: String,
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
    pub(super) receipt_digest: String,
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

fn version(kind: Kind) -> u8 {
    match kind {
        Kind::Note => 1,
        Kind::Create
        | Kind::Update
        | Kind::DependencyAdd
        | Kind::DependencyRemove
        | Kind::SetParent => 2,
        Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => 3,
        Kind::AreaCreate
        | Kind::ProjectCreate
        | Kind::ProjectAddIssue
        | Kind::ProjectSetSlug
        | Kind::BotRegister
        | Kind::BotRetire
        | Kind::Transition(_) => 4,
    }
}

impl Pending {
    pub(super) fn from_staged_write(
        request: &WriteIdentity<'_>,
        record_id: String,
        workspace_id: &str,
        launch_nonce: &str,
        session_id: u64,
        base: &str,
        receipt: &HistoricalReceipt,
    ) -> Self {
        let mut marker = Self {
            version: version(request.kind),
            kind: (!matches!(request.kind, Kind::Note)).then_some(request.kind),
            workspace_id: workspace_id.to_owned(),
            launch_nonce: launch_nonce.to_owned(),
            session_id,
            request_id: request.request_id.to_owned(),
            base_commit: base.to_owned(),
            fingerprint: request.fingerprint.to_owned(),
            area_id: request.area_id.map(str::to_owned),
            parent_id: None,
            issue_id: None,
            artifact_id: None,
            project_id: None,
            bot_id: None,
            receipt_digest: receipt_digest(receipt),
        };
        match request.kind {
            Kind::AreaCreate => marker.parent_id = marker.area_id.replace(record_id),
            Kind::ArtifactCreate | Kind::ArtifactUpdate | Kind::Linked(_) => {
                marker.artifact_id = Some(record_id);
            }
            Kind::ProjectCreate | Kind::ProjectAddIssue | Kind::ProjectSetSlug => {
                marker.project_id = Some(record_id);
            }
            Kind::BotRegister | Kind::BotRetire => {
                marker.area_id = None;
                marker.bot_id = Some(record_id);
            }
            _ => marker.issue_id = Some(record_id),
        }
        marker
    }

    pub(crate) fn read(bytes: &[u8], workspace: &str, nonce: &str) -> Result<Self, HiveError> {
        let marker: Self = workflow::parse_json_object::<_, serde_json::Error>(
            serde_json::from_slice(bytes).map_err(|_| uncertain())?,
        )
        .map_err(|_| uncertain())?;
        marker.validate(workspace, nonce)?;
        Ok(marker)
    }

    pub(super) fn operation(&self) -> Result<Kind, HiveError> {
        let kind = match self.kind {
            None => Kind::Note,
            Some(Kind::Note) => return Err(uncertain()), // v1 must omit kind.
            Some(kind) => kind,
        };
        if self.version != version(kind) || self.record_id(kind).is_none() {
            return Err(uncertain());
        }

        // Only Area creation may carry a parent. Every other operation
        // carries exactly one non-Area record ID, checked above by kind.
        let records = [
            &self.issue_id,
            &self.artifact_id,
            &self.project_id,
            &self.bot_id,
        ]
        .into_iter()
        .flatten()
        .count();
        if matches!(kind, Kind::AreaCreate) {
            if records != 0 || self.parent_id == self.area_id {
                return Err(uncertain());
            }
            return Ok(kind);
        }
        if records != 1 || self.parent_id.is_some() {
            return Err(uncertain());
        }
        let valid_scope = match kind {
            Kind::ArtifactCreate | Kind::ArtifactUpdate => true,
            Kind::ProjectCreate | Kind::ProjectSetSlug | Kind::BotRegister | Kind::BotRetire => {
                self.area_id.is_none()
            }
            _ => self.area_id.is_some(),
        };
        if !valid_scope {
            return Err(uncertain());
        }
        Ok(kind)
    }

    pub(super) fn area_scope(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::AreaCreate => self.parent_id.as_deref(),
            _ => self.area_id.as_deref(),
        }
    }

    pub(super) fn record_id(&self, kind: Kind) -> Option<&str> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dolt::writes::{digest, encode, issue_transition, linked};
    use serde_json::{Value, json};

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
            (
                Kind::DependencyAdd,
                "issue.add-dependency",
                2,
                Some(area),
                &issue_ids,
            ),
            (
                Kind::DependencyRemove,
                "issue.remove-dependency",
                2,
                Some(area),
                &issue_ids,
            ),
            (
                Kind::SetParent,
                "issue.set-parent",
                2,
                Some(area),
                &issue_ids,
            ),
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

            // A stray identifier must not select a different recovery target.
            for field in ["issue_id", "artifact_id", "project_id", "bot_id"] {
                let mut changed = json!(marker);
                if changed.get(field).is_some() {
                    changed.as_object_mut().unwrap().remove(field);
                } else {
                    changed[field] = json!(record);
                }
                assert!(
                    Pending::read(changed.to_string().as_bytes(), "workspace", "launch").is_err(),
                    "{name} with changed {field}"
                );
            }
            let mut wrong_version = json!(marker);
            wrong_version["version"] = json!(version + 1);
            assert!(
                Pending::read(wrong_version.to_string().as_bytes(), "workspace", "launch").is_err()
            );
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
