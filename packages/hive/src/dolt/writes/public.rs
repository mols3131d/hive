//! Project verified write records onto the CLI contract. Persistence, proof
//! checks and fingerprint inputs always use the original operation names.

use serde_json::Value;

pub(in crate::dolt) const TASK_OPERATIONS: &[(&str, &str)] = &[
    ("issue.create", "task.create"),
    ("issue.update", "task.update"),
    ("issue.note", "task.note"),
    ("issue.select", "task.select"),
    ("issue.claim", "task.claim"),
    ("issue.release", "task.release"),
    ("issue.recover", "task.recover"),
    ("issue.submit", "task.submit"),
    ("issue.submit-epic", "task.submit-epic"),
    ("issue.request-changes", "task.request-changes"),
    ("issue.accept", "task.accept"),
    ("issue.cancel", "task.cancel"),
    ("issue.reopen", "task.reopen"),
    ("issue.add-dependency", "task.add-dependency"),
    ("issue.remove-dependency", "task.remove-dependency"),
    ("issue.set-parent", "task.set-parent"),
    ("project.add-issue", "project.add-task"),
    ("artifact.create-for-issue", "artifact.create-for-task"),
    ("artifact.link-issue", "artifact.link-task"),
    ("artifact.update-for-issue", "artifact.update-for-task"),
];

pub(in crate::dolt) fn operation(name: &str) -> &str {
    TASK_OPERATIONS
        .iter()
        .find_map(|&(stored, public)| (stored == name).then_some(public))
        .unwrap_or(name)
}

fn endpoint(value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    for (stored, public) in [
        ("issue_id", "task_id"),
        ("issue_revision", "task_revision"),
        ("previous_issue_revision", "previous_task_revision"),
        ("expected_issue_revision", "expected_task_revision"),
    ] {
        if let Some(value) = fields.remove(stored) {
            fields.insert(public.into(), value);
        }
    }
}

// These are closed, typed scope/result objects. Do not visit arbitrary maps,
// request content (including schema and Skill names), or user strings.
pub(in crate::dolt) fn fields(mut value: Value) -> Value {
    endpoint(&mut value);
    if let Some(fields) = value.as_object_mut() {
        if let Some(child) = fields.remove("issue") {
            fields.insert("task".into(), child);
        }
        for key in ["task", "parent", "old_parent", "membership", "link", "stop"] {
            if let Some(nested) = fields.get_mut(key) {
                endpoint(nested);
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projects_verified_effects_without_rewriting_references_or_revision_values() {
        let stored = json!({
            "issue_id":"T", "issue_revision":"issue.create",
            "previous_issue_revision":"issue", "result_evidence_ref":"issue:123",
            "holder_ref":"issue_id"
        });
        assert_eq!(
            fields(stored.clone()),
            json!({
                "task_id":"T", "task_revision":"issue.create",
                "previous_task_revision":"issue", "result_evidence_ref":"issue:123",
                "holder_ref":"issue_id"
            })
        );
        let relation = fields(json!({"issue":stored,"old_parent":null,"parent":stored}));
        assert!(relation.get("issue").is_none());
        assert_eq!(relation["task"], fields(stored.clone()));
        assert_eq!(relation["parent"], fields(stored));
        assert_eq!(relation["old_parent"], Value::Null);
    }

    #[test]
    fn only_known_operation_discriminators_change() {
        for &(stored, public) in TASK_OPERATIONS {
            let kind: super::super::Kind = serde_json::from_value(json!(stored)).unwrap();
            assert_eq!(operation(kind.name()), public);
            assert_eq!(json!(kind), stored);
        }
        assert_eq!(operation("area.create"), "area.create");
    }
}
