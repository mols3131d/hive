//! Review an already normalized write. Only the writer supplies binding fields.
//! Never take scope, content, fingerprints or effects from preview output.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{Decision, Kind, digest, invalid, read_decision, workflow};
use crate::cli::{ReviewDecision, WriteReview};
use crate::dolt::DoltSuccess;
use crate::error::HiveError;
use crate::workspace::config::Candidate;
use crate::workspace::runtime::{RuntimeTarget, with_owned_snapshot};

pub(in crate::dolt) struct Request<'a> {
    pub(in crate::dolt) kind: Kind,
    pub(in crate::dolt) actor: &'a str,
    pub(in crate::dolt) request_id: &'a str,
    pub(in crate::dolt) fingerprint: String,
    // Only fields also required by the operation's evidence schema.
    pub(in crate::dolt) scope: Value,
    pub(in crate::dolt) content: Value,
    pub(in crate::dolt) effect: &'static str,
}

#[derive(Serialize)]
struct Binding<'a> {
    version: u8,
    operation: &'static str,
    workspace_id: &'a str,
    actor_ref: &'a str,
    request_id: &'a str,
    fingerprint: &'a str,
    #[serde(flatten)]
    scope: &'a Value,
}

#[derive(Serialize)]
struct Evidence<'a> {
    #[serde(flatten)]
    binding: Binding<'a>,
    authorization_ref: &'a str,
    evidence_id: &'a str,
    revision: &'a str,
    source_ref: &'a str,
    issuer_ref: &'a str,
    valid_from: &'a str,
    expires_at: &'a str,
    withdrawn: bool,
}

impl Request<'_> {
    pub(in crate::dolt) fn run_routine<E: DeserializeOwned, S: DeserializeOwned>(
        self,
        workspace: &Candidate,
        target: RuntimeTarget<'_>,
        input: &WriteReview,
        execute: impl FnOnce(String, super::Proof<E, S>) -> Result<DoltSuccess, HiveError>,
    ) -> Result<DoltSuccess, HiveError> {
        if input.routine_agent() {
            let routine = super::Routine::new(
                self.kind,
                workspace.workspace_id(),
                self.actor,
                self.request_id,
                &self.fingerprint,
            );
            let scope = serde_json::from_value(self.scope).map_err(|_| workflow::unverified())?;
            return execute(self.fingerprint, super::Proof::Routine { routine, scope });
        }
        self.run(workspace, target, input, |fingerprint, decision| {
            execute(fingerprint, super::Proof::reviewed(decision)?)
        })
    }

    pub(in crate::dolt) fn run<E: DeserializeOwned>(
        self,
        workspace: &Candidate,
        target: RuntimeTarget<'_>,
        input: &WriteReview,
        execute: impl FnOnce(String, Decision<E>) -> Result<DoltSuccess, HiveError>,
    ) -> Result<DoltSuccess, HiveError> {
        crate::diagnostics::stage(crate::diagnostics::Stage::Workflow);
        if let Some(path) = &input.evidence_file {
            return execute(self.fingerprint, read_decision(path)?);
        }
        let binding = Binding {
            version: 1,
            operation: self.kind.name(),
            workspace_id: workspace.workspace_id(),
            actor_ref: self.actor,
            request_id: self.request_id,
            fingerprint: &self.fingerprint,
            scope: &self.scope,
        };
        // The receipt fingerprint deliberately excludes the request UUID.
        // Bind both and the presentation, independently of the observed HEAD:
        // a retry can still reconcile an earlier, possibly committed attempt.
        // Bind the review ID to exactly the public request presented to
        // the operator. Keep the typed binding above for durable evidence.
        let mut preview = super::public::fields(json!(binding));
        preview["operation"] = json!(super::public::operation(binding.operation));
        let request = json!({
            "binding": preview, "content": self.content, "expected_effect": self.effect,
        });
        if input.draft_preview {
            // Status never authorizes applying a draft.
            // The caller supplies the surrounding snapshot and presentation.
            return Ok(DoltSuccess {
                context: Value::Null,
                data: json!({"request": request}),
            });
        }
        let review_id = digest(request.to_string().as_bytes());
        if input.preview {
            return with_owned_snapshot(workspace, target, |snapshot| {
                Ok(DoltSuccess {
                    context: json!({
                        "workspace_id": workspace.workspace_id(), "db_commit": snapshot.commit,
                    }),
                    data: json!({
                        "outcome": "preview",
                        "request": request,
                        "review_id": review_id,
                        "decision_required": if input.caller == crate::cli::Caller::Agent {
                            "For an assigned routine write, repeat the same request without --preview. Keep --agent, actor, scope, observations and original request ID."
                        } else {
                            "Operator only: --review-id ID --decision allow|deny|withdrawn. Allow executes with --authorization --evidence-id --evidence-revision --source-ref --issuer-ref --valid-from --expires-at. State and authority are checked at execution."
                        },
                    }),
                })
            });
        }

        let input = &input.inline;
        if input.review_id.as_ref() != Some(&review_id)
            || input.decision != Some(ReviewDecision::Allow)
        {
            return Err(workflow::unverified());
        }
        let evidence = Evidence {
            binding,
            authorization_ref: required(&input.authorization)?,
            evidence_id: required(&input.evidence_id)?,
            revision: required(&input.evidence_revision)?,
            source_ref: required(&input.source_ref)?,
            issuer_ref: required(&input.issuer_ref)?,
            valid_from: required(&input.valid_from)?,
            expires_at: required(&input.expires_at)?,
            withdrawn: false,
        };
        // Use the same closed wire types and size limit as --evidence-file.
        let bytes = serde_json::to_vec(&json!({"decision": "allow", "evidence": evidence}))
            .map_err(|_| workflow::unverified())?;
        if bytes.len() > workflow::MAX_DECLARATION_BYTES {
            return Err(workflow::unverified());
        }
        let decision = serde_json::from_slice(&bytes).map_err(|_| workflow::unverified())?;
        execute(self.fingerprint, decision)
    }
}

fn required(value: &Option<String>) -> Result<&str, HiveError> {
    value.as_deref().ok_or_else(|| invalid(
        "Allow requires --authorization, --evidence-id, --evidence-revision, --source-ref, --issuer-ref, --valid-from and --expires-at.",
    ))
}
