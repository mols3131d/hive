//! Inspect one request in the committed, authenticated workspace snapshot.

use crate::cli::{CommonOptions, OperationShowArgs};
use crate::error::{ErrorCode, HiveError};

use super::{DoltFailure, DoltSuccess, DoltTarget, is_uuid, is_uuid_v7};

pub(crate) fn show(
    common: &CommonOptions,
    args: &OperationShowArgs,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    show_inner(
        common,
        args,
        #[cfg(target_os = "linux")]
        None,
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn show_registered(
    common: &CommonOptions,
    args: &OperationShowArgs,
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    show_inner(common, args, Some((workspace, target)))
}

fn show_inner(
    common: &CommonOptions,
    args: &OperationShowArgs,
    #[cfg(target_os = "linux")] registered: Option<(
        &crate::workspace::config::Candidate,
        crate::workspace::runtime::RuntimeTarget<'_>,
    )>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let request = exact_id(
        args.request_id.as_deref(),
        is_uuid,
        "Select a canonical request UUID.",
    )?;
    if let Some(planning) = args.planning {
        #[cfg(target_os = "linux")]
        return inspect_planning(common, args, request, planning, registered);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = planning;
            return Err(DoltFailure::without_context(HiveError::new(
                ErrorCode::NotImplemented,
                "Planning receipt inspection requires a verified Linux workspace runtime.",
            )));
        }
    }
    let area = exact_id(
        args.area.as_deref(),
        is_uuid_v7,
        "Select an exact Area UUIDv7.",
    )?;
    let issue = exact_id(
        args.issue.as_deref(),
        is_uuid_v7,
        "Select an exact Task UUIDv7.",
    )?;
    let invocation = exact_id(
        args.invocation_id.as_deref(),
        is_uuid,
        "Select a canonical invocation UUID.",
    )?;
    let (Some(actor), Some(path)) = (args.actor.as_deref(), args.evidence_file.as_deref()) else {
        return Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::AuthorityUnverified,
            "Operation inspection requires an explicit actor and current workflow evidence.",
        )));
    };
    #[cfg(not(target_os = "linux"))]
    let target = DoltTarget::parse(&args.target).map_err(DoltFailure::without_context)?;

    #[cfg(target_os = "linux")]
    {
        use super::context_evidence::read_evidence_bytes;
        use super::workflow;

        let target = match registered {
            Some((_, target)) => target,
            None => DoltTarget::parse(&args.target)
                .map_err(DoltFailure::without_context)?
                .into(),
        };
        if !workflow::valid_ref(actor) {
            return Err(DoltFailure::without_context(HiveError::new(
                ErrorCode::InvalidArgument,
                "Supply a bounded nonempty actor reference.",
            )));
        }
        let explicit;
        let workspace = match registered {
            Some((workspace, _)) => workspace,
            None => {
                explicit = crate::workspace::config::read_explicit(
                    common.workspace.as_deref().expect("validated workspace"),
                )
                .map_err(DoltFailure::without_context)?;
                &explicit
            }
        };
        crate::diagnostics::stage(crate::diagnostics::Stage::Workflow);
        let evidence = read_evidence_bytes(path, workflow::MAX_DECLARATION_BYTES)
            .map_err(DoltFailure::without_context)?;
        let selected = Selection {
            request,
            area,
            issue,
            actor,
            invocation,
            evidence: &evidence,
        };
        let report = crate::workspace::runtime::with_operation_snapshot(
            workspace,
            target,
            |snapshot, pending| inspect(snapshot, workspace.policy_revision(), &selected, pending),
        )
        .map_err(DoltFailure::without_context)?;
        crate::diagnostics::receipt("confirmed");
        Ok(report)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (
            common, target, request, area, issue, actor, invocation, path,
        );
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Operation inspection requires a verified Linux workspace runtime.",
        )))
    }
}

#[cfg(target_os = "linux")]
fn inspect_planning(
    common: &CommonOptions,
    args: &OperationShowArgs,
    request: &str,
    planning: crate::cli::PlanningOperation,
    registered: Option<(
        &crate::workspace::config::Candidate,
        crate::workspace::runtime::RuntimeTarget<'_>,
    )>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    use super::writes::{Kind, PlanningInspection};
    use crate::cli::PlanningOperation;

    let workspace_path = common.workspace.as_deref().ok_or_else(|| {
        DoltFailure::without_context(HiveError::new(
            ErrorCode::InvalidArgument,
            "Planning receipt inspection requires --workspace.",
        ))
    })?;
    let actor = exact_id(
        args.actor.as_deref(),
        workflow::valid_ref,
        "Supply the original actor reference.",
    )?;
    let area = args.area.as_deref();
    let project = args.target_project.as_deref();
    let issue = args.issue.as_deref();
    let fingerprint = args.fingerprint.as_deref();
    if fingerprint.is_some_and(|value| !receipt_history::valid_sha256(value)) {
        return Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::InvalidArgument,
            "Supply the original lowercase request fingerprint.",
        )));
    }
    let kind = match (planning, area, project, issue) {
        (PlanningOperation::AreaCreate, area, None, None) if area.is_none_or(is_uuid_v7) => {
            Kind::AreaCreate
        }
        (PlanningOperation::ProjectCreate, None, None, None) => Kind::ProjectCreate,
        (PlanningOperation::ProjectAddIssue, Some(area), Some(project), Some(issue))
            if [area, project, issue].into_iter().all(is_uuid_v7) =>
        {
            Kind::ProjectAddIssue
        }
        _ => {
            return Err(DoltFailure::without_context(HiveError::new(
                ErrorCode::InvalidArgument,
                "Supply the original Area, Project and Task scope for this planning operation.",
            )));
        }
    };
    let explicit;
    let (workspace, target) = match registered {
        Some(context) => context,
        None => {
            explicit = crate::workspace::config::read_explicit(workspace_path)
                .map_err(DoltFailure::without_context)?;
            (
                &explicit,
                DoltTarget::parse(&args.target)
                    .map_err(DoltFailure::without_context)?
                    .into(),
            )
        }
    };
    let inspection = PlanningInspection {
        kind,
        request,
        actor,
        area,
        project,
        issue,
        fingerprint,
    };
    crate::workspace::runtime::with_operation_snapshot(workspace, target, |snapshot, pending| {
        inspection.inspect(snapshot, pending)
    })
    .map_err(DoltFailure::without_context)
}

fn exact_id<'a>(
    value: Option<&'a str>,
    valid: fn(&str) -> bool,
    message: &'static str,
) -> Result<&'a str, Box<DoltFailure>> {
    value.filter(|id| valid(id)).ok_or_else(|| {
        DoltFailure::without_context(HiveError::new(ErrorCode::InvalidArgument, message))
    })
}

#[cfg(target_os = "linux")]
use super::{Snapshot, receipt_history, workflow, writes::public};
#[cfg(target_os = "linux")]
use serde_json::{Value, json};

#[cfg(target_os = "linux")]
struct Selection<'a> {
    request: &'a str,
    area: &'a str,
    issue: &'a str,
    actor: &'a str,
    invocation: &'a str,
    evidence: &'a [u8],
}

#[cfg(target_os = "linux")]
fn inspect(
    snapshot: &mut Snapshot,
    policy_revision: &str,
    selected: &Selection<'_>,
    pending: bool,
) -> Result<DoltSuccess, HiveError> {
    use crate::diagnostics::{self, Stage};
    diagnostics::stage(Stage::Workflow);
    let observed = super::context_resolve::observe_time()?;
    let commit = snapshot.commit.clone();
    workflow::verify(
        &workflow::Request {
            actor_ref: selected.actor,
            bot_id: None,
            invocation_id: selected.invocation,
            observed_at: observed,
            input: Some(workflow::CurrentInput::OperatorRequest(selected.evidence)),
        },
        &workflow::Expected {
            workspace_id: &snapshot.workspace_id,
            db_commit: &commit,
            area_id: selected.area,
            issue_id: selected.issue,
            operation: workflow::Operation::InspectOperationReceipt,
            record_kind: workflow::RecordKind::OperationReceipt,
            record_id: selected.request,
            record_revision: &commit,
        },
    )?;
    diagnostics::stage(Stage::Database);
    let issues: Vec<(String, String)> = snapshot.exec_rows(
        |commit| {
            format!(
                "SELECT i.area_id, i.status FROM issues AS OF '{commit}' AS i
            JOIN areas AS OF '{commit}' AS a ON CAST(a.id AS BINARY) = CAST(i.area_id AS BINARY)
            WHERE CAST(i.id AS BINARY) = ? LIMIT 2"
            )
        },
        (selected.issue,),
    )?;
    let [(owner, status)] = issues.as_slice() else {
        return Err(workflow::unverified());
    };
    if owner != selected.area {
        return Err(workflow::unverified());
    }

    diagnostics::stage(Stage::Receipt);
    let Some(receipt) = receipt_history::receipt_at(snapshot, selected.request, &commit, None)
        .map_err(|_| uncertain())?
    else {
        return Err(if pending {
            uncertain()
        } else {
            HiveError::new(
                ErrorCode::NotFound,
                "The request is absent from the verified committed snapshot.",
            )
        });
    };
    let (introduced, result) = if let Some(operation) =
        super::issue::transition::Operation::parse(&receipt.kind)
    {
        let record = super::issue::transition::check_scope(
            snapshot,
            operation,
            selected.request,
            selected.area,
            selected.issue,
            selected.actor,
            &receipt,
        )?;
        let introduced =
            receipt_history::receipt_introduction(snapshot, selected.request, &receipt)
                .map_err(|_| uncertain())?;
        let result =
            super::issue::transition::verify_effect(snapshot, &introduced, &receipt, &record)
                .map_err(|_| uncertain())?;
        (introduced, result)
    } else if receipt.kind == super::issue::update::KIND {
        let scoped = super::issue::update::check_scope(
            snapshot,
            selected.request,
            selected.area,
            selected.issue,
            selected.actor,
            &receipt,
        )?;
        let introduced =
            receipt_history::receipt_introduction(snapshot, selected.request, &receipt)
                .map_err(|_| uncertain())?;
        let result = super::issue::update::verify_effect(snapshot, &introduced, &receipt, &scoped)
            .map_err(|_| uncertain())?;
        (introduced, result)
    } else if receipt.kind == super::issue::create::KIND {
        let result = super::issue::create::check_scope(
            snapshot,
            selected.request,
            selected.area,
            Some(selected.issue),
            selected.actor,
            &receipt,
        )?;
        let introduced =
            receipt_history::receipt_introduction(snapshot, selected.request, &receipt)
                .map_err(|_| uncertain())?;
        super::issue::create::verify_effect(snapshot, &introduced, &receipt, &result)
            .map_err(|_| uncertain())?;
        (introduced, json!(result))
    } else {
        let result = super::issue::note::check_scope(
            snapshot,
            selected.request,
            selected.area,
            selected.issue,
            selected.actor,
            &receipt,
        )?;
        let introduced =
            receipt_history::receipt_introduction(snapshot, selected.request, &receipt)
                .map_err(|_| uncertain())?;
        super::issue::note::verify_effect(snapshot, &introduced, &receipt, &result, None)
            .map_err(|_| uncertain())?;
        (introduced, json!(result.result))
    };
    let claim = current_claim(snapshot, selected.issue, status)?;
    let observed_at = workflow::format_observed_at(observed);
    Ok(DoltSuccess {
        context: json!({
            "workspace_id": snapshot.workspace_id, "db_commit": commit,
            "policy_revision": policy_revision, "observed_at": observed_at,
            "scope": {"area_id": selected.area, "task_id": selected.issue},
        }),
        data: json!({
            "request_id": selected.request, "kind": public::operation(&receipt.kind), "outcome": "confirmed",
            "base_commit": receipt.base_commit, "confirmed_commit": introduced,
            "result": public::fields(result), "current_claim": claim,
        }),
    })
}

#[cfg(target_os = "linux")]
fn current_claim(snapshot: &mut Snapshot, issue: &str, status: &str) -> Result<Value, HiveError> {
    let claim = super::issue::transition::Claim::read(
        &mut snapshot.connection,
        issue,
        Some(&snapshot.commit),
    )?;
    match claim {
        None if matches!(status, "backlog" | "todo" | "review" | "done" | "cancelled") => {
            Ok(Value::Null)
        }
        Some(claim) if status == "in-progress" => {
            Ok(json!({"claim_id": claim.id, "holder_ref": claim.holder}))
        }
        _ => Err(workflow::unverified()),
    }
}

#[cfg(target_os = "linux")]
fn uncertain() -> HiveError {
    HiveError::new(
        ErrorCode::CommitUncertain,
        "The durable outcome could not be established.",
    )
}
