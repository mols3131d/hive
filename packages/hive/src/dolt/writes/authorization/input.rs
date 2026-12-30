//! Only a caller-supplied decision crosses this boundary. Inline decisions,
//! fingerprints and historical receipts keep their original typed encoding.

use std::{collections::BTreeMap, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeOwned, MapAccess, Visitor},
};
use serde_json::value::{RawValue, to_raw_value};

use super::{Decision, workflow};
use crate::dolt::writes::TASK_OPERATIONS;
use crate::error::HiveError;

// Preserve raw fields for the closed evidence decoder, including duplicate
// detection in fields such as review.binding that we never need to inspect.
pub(super) struct Fields(BTreeMap<String, Box<RawValue>>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;

        impl<'de> Visitor<'de> for Object {
            type Value = Fields;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a workflow evidence object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if fields.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate evidence field"));
                    }
                }
                Ok(Fields(fields))
            }
        }

        deserializer.deserialize_map(Object)
    }
}

impl Fields {
    fn rename(&mut self, public: &str, stored: &str) -> Result<(), HiveError> {
        if self.0.contains_key(stored) {
            return Err(workflow::unverified());
        }
        if let Some(value) = self.0.remove(public) {
            self.0.insert(stored.to_owned(), value);
        }
        Ok(())
    }

    fn endpoint(&mut self) -> Result<(), HiveError> {
        self.rename("task_id", "issue_id")?;
        self.rename("expected_task_revision", "expected_issue_revision")
    }

    fn nested(
        &mut self,
        key: &str,
        edit: fn(&mut Self) -> Result<(), HiveError>,
    ) -> Result<(), HiveError> {
        if let Some(raw) = self.0.get_mut(key)
            && raw.get() != "null"
        {
            let mut fields: Self =
                serde_json::from_str(raw.get()).map_err(|_| workflow::unverified())?;
            edit(&mut fields)?;
            *raw = to_raw_value(&fields.0).map_err(|_| workflow::unverified())?;
        }
        Ok(())
    }

    fn operation(&mut self) -> Result<(), HiveError> {
        let value = self
            .0
            .get_mut("operation")
            .ok_or_else(workflow::unverified)?;
        let name: String = serde_json::from_str(value.get()).map_err(|_| workflow::unverified())?;
        for &(stored, public) in TASK_OPERATIONS {
            if name == stored {
                return Err(workflow::unverified());
            }
            if name == public {
                *value = to_raw_value(stored).map_err(|_| workflow::unverified())?;
                break;
            }
        }
        Ok(())
    }
}

pub(super) fn decode<E: DeserializeOwned>(
    input: Decision<Fields>,
) -> Result<Decision<E>, HiveError> {
    let mut fields = input.evidence;
    // Earlier approval files emitted a null placeholder. Current writes
    // never store it, and must not accept an identity supplied by the caller.
    if let Some(value) = fields.0.remove("bot_id")
        && value.get() != "null"
    {
        return Err(workflow::unverified());
    }
    fields.operation()?;
    fields.endpoint()?;
    fields.rename("task", "issue")?;
    for key in ["link", "membership", "stop"] {
        fields.nested(key, Fields::endpoint)?;
    }
    for key in ["issue", "parent", "old_parent", "prerequisite"] {
        fields.nested(key, |grant| grant.nested("endpoint", Fields::endpoint))?;
    }
    let raw = to_raw_value(&fields.0).map_err(|_| workflow::unverified())?;
    Ok(Decision {
        decision: input.decision,
        evidence: serde_json::from_str(raw.get()).map_err(|_| workflow::unverified())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn evidence(raw: &str) -> Result<Value, HiveError> {
        let wire = format!(r#"{{"decision":"allow","evidence":{raw}}}"#);
        let input = serde_json::from_str(&wire).map_err(|_| workflow::unverified())?;
        Ok(decode::<Value>(input)?.evidence)
    }

    #[test]
    fn old_empty_identity_is_not_written_into_a_new_decision() {
        assert_eq!(
            evidence(r#"{"operation":"task.create","bot_id":null}"#).unwrap(),
            json!({"operation":"issue.create"})
        );
        assert!(evidence(r#"{"operation":"task.create","bot_id":"someone"}"#).is_err());
    }

    #[test]
    fn public_decisions_use_the_receipt_encoding_only_for_known_bindings() {
        for &(stored, public) in TASK_OPERATIONS {
            let raw = json!({"operation": public, "source_ref": stored, "issuer_ref": public});
            assert_eq!(
                evidence(&raw.to_string()).unwrap(),
                json!({"operation": stored, "source_ref": stored, "issuer_ref": public})
            );
            assert!(evidence(&json!({"operation": stored}).to_string()).is_err());
        }
        for (operation, key) in [
            ("task.submit", "stop"),
            ("project.add-task", "membership"),
            ("artifact.link-task", "link"),
        ] {
            let raw = json!({"operation": operation, key: {"task_id": "T"}});
            assert_eq!(
                evidence(&raw.to_string()).unwrap()[key],
                json!({"issue_id": "T"})
            );
        }
        let endpoint =
            json!({"endpoint": {"task_id": "T", "expected_task_revision": "issue.create"}});
        let raw = json!({"operation": "task.set-parent", "task": endpoint, "parent": endpoint, "old_parent": null});
        let decoded = evidence(&raw.to_string()).unwrap();
        assert_eq!(
            decoded["issue"],
            json!({"endpoint": {"issue_id": "T", "expected_issue_revision": "issue.create"}})
        );
        assert_eq!(decoded["parent"], decoded["issue"]);
    }

    #[test]
    fn typed_link_decision_round_trips_to_its_historical_proof() {
        use crate::dolt::artifact::linked::{Link, Operation};
        use crate::dolt::writes::public;

        #[derive(Deserialize, serde::Serialize)]
        #[serde(deny_unknown_fields)]
        struct Binding {
            operation: Operation,
            link: Link,
        }

        let stored = json!({
            "operation": "artifact.create-for-issue", "link": {
                "area_id": "area", "issue_id": "task", "expected_target_revision": "revision",
                "artifact_id": null, "expected_artifact_revision": null, "document_index": 0
            }
        });
        let mut preview = public::fields(stored.clone());
        preview["operation"] = json!(public::operation(stored["operation"].as_str().unwrap()));
        assert_eq!(preview["link"]["task_id"], "task");
        let wire = json!({"decision": "allow", "evidence": preview});
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("issue.create.json");
        let mut bytes = serde_json::to_vec(&wire).unwrap();
        bytes.resize(workflow::MAX_DECLARATION_BYTES, b' ');
        std::fs::write(&file, &bytes).unwrap();
        let binding = super::super::read_decision::<Binding>(&file)
            .unwrap()
            .evidence;
        assert_eq!(binding.link.issue_id.as_deref(), Some("task"));
        let proof = json!(binding);
        assert_eq!(proof, stored);
        assert!(serde_json::from_value::<Binding>(proof).is_ok());

        bytes.push(b' ');
        std::fs::write(&file, &bytes).unwrap();
        assert!(matches!(
            super::super::read_decision::<Binding>(&file),
            Err(error) if matches!(error.code, crate::error::ErrorCode::ContextLimit)
        ));
    }

    #[test]
    fn rejects_duplicates_old_fields_and_positional_arrays() {
        for raw in [
            r#"{"operation":"task.note","task_id":"T","issue_id":"T"}"#,
            r#"{"operation":"task.note","expected_issue_revision":"T"}"#,
            r#"{"operation":"task.note","operation":"task.note"}"#,
            r#"{"operation":"task.note","task_id":"T","t\u0061sk_id":"T"}"#,
            r#"{"operation":"task.submit","stop":{"issue_id":"T"}}"#,
            r#"{"operation":"task.add-dependency","prerequisite":{"endpoint":{"task_id":"T","task_id":"T"}}}"#,
            r#"{"operation":"project.add-task","membership":[]}"#,
            r#"{"operation":"artifact.link-task","link":{"task_id":"T","issue_id":"T"}}"#,
            r#"{"operation":"task.set-parent","issue":{}}"#,
            r#"["task.submit"]"#,
        ] {
            assert!(evidence(raw).is_err(), "{raw}");
        }
    }
}
