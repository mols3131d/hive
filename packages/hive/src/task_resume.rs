//! Read-only guidance. Neither a saved Skill reference nor a host observation
//! establishes execution authority or changes a Task's workflow.

pub(crate) fn next_steps(
    status: &str,
    kind: &str,
    has_schema: bool,
    has_documents: bool,
) -> Vec<&'static str> {
    let mut steps = Vec::new();
    if has_schema {
        steps.push(
            "Ask the operator to inspect the saved schema object with config task-schema --snapshot PATH and repeat --host-skill STATE:NAME for actual host observations. Pause affected work for missing, disabled, conflicting or mismatched Skills.",
        );
        steps.push(if has_documents {
            "Read authorized documents at their current revisions. Only unwritten names accept a first write."
        } else {
            "Named documents need storage schema 4. Ask the operator to review workspace migrate-task-artifacts before writing one."
        });
    }
    steps.push(match status {
        "backlog" => "Check acceptance criteria and add any missing criteria with task update. Use task select to move this Task to todo.",
        "todo" if kind == "epic" => "Epics cannot be claimed. Resolve the children before task submit-epic.",
        "todo" => "Inspect handoffs with context resolve --task TASK --list-handoffs. Check task ready or task blocked before task claim with the latest Task revision and a fresh execution holder.",
        "in-progress" => "Only the current holder may add progress or handoff notes with task note. After verified stop, use task submit for review or task release for handoff. A replacement must wait for release or reviewed task recover before a fresh Claim.",
        "review" => "An independent reviewer can use task request-changes or task accept with the submission ID. Re-read the Task revision after linking any findings.",
        "done" | "cancelled" => "This Task is closed. Use task reopen only for an authorized scope change.",
        _ => "Check the Task status before resuming.",
    });
    steps
}

#[cfg(unix)]
pub(crate) fn skill_guidance(mut data: serde_json::Value) -> serde_json::Value {
    let mut steps = Vec::new();
    if data["disabled_skills"]
        .as_array()
        .is_some_and(|off| !off.is_empty())
    {
        steps.push("Pause work that depends on disabled Skills even if loaded. Ask the user before re-enabling them in local defaults.");
    }
    if let Some(host) = data["host_skills"].as_object() {
        if host.values().any(|state| state == "missing") {
            steps.push("Pause affected work and ask the user to make the missing Skills available. Do not install or substitute them automatically.");
        }
        if host
            .values()
            .any(|state| state == "conflict" || state == "version-mismatch")
        {
            steps.push("Pause affected work for a user decision on conflicting instructions or versions. Report the host state again after resolution.");
        }
    }
    if !steps.is_empty() {
        data["next_steps"] = serde_json::json!(steps);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_preserves_unselected_work_and_exclusive_claims() {
        let legacy = next_steps("todo", "bug", false, false);
        assert_eq!(legacy.len(), 1);
        assert!(legacy[0].contains("task claim"));
        let active = next_steps("in-progress", "task", true, true);
        assert!(active[0].contains("--snapshot"));
        assert!(active[1].contains("unwritten"));
        let old = next_steps("todo", "task", true, false);
        assert!(old[1].contains("migrate-task-artifacts"));
        assert!(active[2].contains("verified stop"));
        assert!(active[2].contains("must wait"));
        assert!(next_steps("todo", "epic", false, false)[0].contains("task submit-epic"));
        assert!(next_steps("review", "feature", false, false)[0].contains("independent reviewer"));
    }

    #[cfg(unix)]
    #[test]
    fn host_reports_are_independent_of_local_enablement_and_never_change_references() {
        let data = serde_json::json!({
            "schema": {"skills":["hivetask-rpi", "issue", "task_id"]},
            "disabled_skills":["hivetask-rpi"],
            "host_skills":{"hivetask-rpi":"loaded", "issue":"missing", "task_id":"version-mismatch"}
        });
        let mut result = skill_guidance(data.clone());
        let steps = result
            .as_object_mut()
            .unwrap()
            .remove("next_steps")
            .unwrap();
        assert_eq!(steps.as_array().unwrap().len(), 3);
        assert_eq!(result, data);
        for state in ["loaded", "conflict"] {
            let result = skill_guidance(serde_json::json!({"host_skills":{"issue":state}}));
            assert_eq!(result.get("next_steps").is_some(), state == "conflict");
        }
    }
}
