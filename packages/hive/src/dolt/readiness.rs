//! A point-in-time, operator-only observation. Never combine results from
//! separate launches or turn an earlier report into authority to start work.

use serde_json::{Value, json};

use crate::cli::{CommonOptions, Format, ReadinessArgs};
use crate::config_file::ScopedDirectory;
use crate::error::{ErrorCode, HiveError};
use crate::workspace_config::{Candidate, saved_work_scope};
use crate::workspace_runtime::{RuntimeTarget, with_operation_snapshot};

use super::context_resolve::{observe_time, verify_references};
use super::issue_readiness::Readiness;
use super::{DoltFailure, Snapshot, is_uuid_v7, records, writes};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Selection,
    Runtime,
    Pending,
    Clean,
    Validation,
    Context,
    Ready,
    Stability,
}

use Check::*;

const CHECKS: [Check; 8] = [
    Selection, Runtime, Pending, Clean, Validation, Context, Ready, Stability,
];

impl Check {
    fn verified(self) -> &'static str {
        match self {
            Selection => "matched",
            Runtime => "owned",
            Pending => "absent",
            Clean => "clean",
            Validation => "valid",
            Context => "verified",
            Ready => "ready",
            Stability => "rechecked",
        }
    }

    fn description(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Selection => (
                "selection",
                "Saved root, workspace and scope match all assertions",
                "Work-root settings, local binding and descriptor",
                "Compare the approved selection with config show for this work root.",
            ),
            Runtime => (
                "runtime",
                "One owned launch and authenticated database",
                "Locked registration, process, store, listener and committed identity",
                "Inspect workspace status and confirm the registered target separately.",
            ),
            Pending => (
                "pending",
                "No pending request",
                "Runtime state under the lifecycle lock",
                "Preserve the request and ask the responsible operator to reconcile it.",
            ),
            Clean => (
                "working_set",
                "Main HEAD matches the snapshot and both change sets are clean",
                "Authenticated HEAD and dolt_status",
                "Ask the operator to inspect HEAD and both change sets.",
            ),
            Validation => (
                "validation",
                "No committed record violations",
                "Workspace validator at the selected commit",
                "Inspect validate --all privately for this workspace.",
            ),
            Context => (
                "context",
                "Exact Issue, owning Area, Project membership and approved reference access",
                "Pinned Role and assets, Context discovery and applicable Directive receipts",
                "Confirm the pins, membership, actor and applicable receipts with the owner.",
            ),
            Ready => (
                "issue_ready",
                "The exact Issue is a to-do feature, task or bug with no blockers",
                "Issue metadata and the ready query at the selected commit",
                "Check this Issue and its blockers with the coordinator.",
            ),
            Stability => (
                "stability",
                "Selection, launch, pending state and clean HEAD remained consistent",
                "Final checks under the same lifecycle lock",
                "Repeat the complete observation when the selection and runtime are stable.",
            ),
        }
    }

    fn check<T>(self, result: Result<T, HiveError>) -> Result<T, Stop> {
        result.map_err(|error| Stop {
            check: self,
            code: error.code,
        })
    }
}

// Preserve only a bounded classification. Underlying errors may contain
// paths, record identifiers, policy references or configuration hints.
struct Stop {
    check: Check,
    code: ErrorCode,
}

impl Stop {
    fn status(&self) -> &'static str {
        use ErrorCode::*;
        match self.code {
            Blocked | PolicyUnavailable => "blocked",
            NotFound if self.check == Selection => "blocked",
            InvalidConfig if self.check == Selection => "fail",
            InvalidArgument | IncompatiblePolicy | InvalidRecord | SchemaIncompatible
            | ConstraintViolation | DirtyConflict | Unauthorized | StaleRevision | NotFound => {
                "fail"
            }
            _ => "unverified",
        }
    }
}

pub(crate) fn observe(
    common: &CommonOptions,
    args: &ReadinessArgs,
) -> Result<Value, Box<DoltFailure>> {
    let (at, stop) = match assess(common, args) {
        Ok((at, stopped)) => (
            Some(super::context_workflow::format_observed_at(at)),
            stopped,
        ),
        Err(stop) => (None, Some(stop)),
    };
    let mut reached = true;
    let mut checks = Vec::new();
    for check in CHECKS {
        let (name, expected, source, action) = check.description();
        let (status, observed, next_action) =
            if let Some(stop) = stop.as_ref().filter(|stop| stop.check == check) {
                reached = false;
                (stop.status(), json!(stop.code), action)
            } else if reached {
                (
                    "pass",
                    json!(check.verified()),
                    "Keep this observation with the current invocation only.",
                )
            } else {
                (
                    "unverified",
                    json!("not established"),
                    "Repeat after resolving the earlier check.",
                )
            };
        checks.push(json!({
            "check": name, "status": status, "expected": expected,
            "observed": observed, "source": source, "next_action": next_action,
        }));
    }
    let status = stop.as_ref().map_or("pass", Stop::status);
    let report = json!({
        "phase": "before_work", "local_only": true, "observed_at": at,
        "status": status, "checks": checks,
    });
    if let Some(stop) = stop {
        let (name, _, _, next) = stop.check.description();
        let mut error = HiveError::new(
            stop.code,
            format!("Local readiness {status} at {name}. {next}"),
        );
        if common.format.unwrap_or_default() == Format::Text {
            error.add_hint(&format!("\n{report:#}"));
        }
        return Err(DoltFailure::with_context(report, error));
    }
    Ok(report)
}

fn assess(
    common: &CommonOptions,
    args: &ReadinessArgs,
) -> Result<(time::OffsetDateTime, Option<Stop>), Stop> {
    let target = Selection.check(RuntimeTarget::registered(&args.target))?;
    let (root, workspace) = Selection.check(saved_selection(common, args))?;
    // Keep the inner result provisional. A failed ownership or marker recheck
    // invalidates every observation made after entering this guard.
    Runtime.check(with_operation_snapshot(
        &workspace,
        target,
        |snapshot, pending| {
            // One instant governs both Directive applicability and the report.
            let at = observe_time()?;
            let result = inspect(snapshot, pending, &root, &workspace, common, args, at);
            Ok((at, result.err()))
        },
    ))
}

fn saved_selection(
    common: &CommonOptions,
    args: &ReadinessArgs,
) -> Result<(ScopedDirectory, Candidate), HiveError> {
    let work_root = common.work_root.as_deref().expect("required work root");
    let (root, saved) = saved_work_scope(work_root)?;
    // Assertions are never passed as overrides to configuration resolution.
    if common.workspace.as_ref() != Some(&saved.workspace.root.path)
        || args.target.workspace_id.as_deref() != Some(saved.workspace.workspace_id())
        || saved.area.as_ref() != Some(&args.area)
        || saved.project.as_deref() != common.project.as_ref().map(|id| id.as_str())
        || !is_uuid_v7(&args.issue)
    {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Selection mismatch.",
        ));
    }
    Ok((root, saved.workspace))
}

fn inspect(
    snapshot: &mut Snapshot,
    pending: bool,
    root: &ScopedDirectory,
    workspace: &Candidate,
    common: &CommonOptions,
    args: &ReadinessArgs,
    observed_at: time::OffsetDateTime,
) -> Result<(), Stop> {
    if pending {
        return Err(Stop {
            check: Pending,
            code: ErrorCode::Blocked,
        });
    }
    Clean.check(writes::require_clean(
        &mut snapshot.connection,
        &snapshot.commit,
    ))?;
    let schema = snapshot.storage_schema_version;
    let diagnostics = Validation.check(records::validate(
        &mut records::RecordReader::Online(snapshot),
        schema,
    ))?;
    if !diagnostics.items.is_empty() {
        return Err(Stop {
            check: Validation,
            code: ErrorCode::ConstraintViolation,
        });
    }
    Context.check(verify_references(
        snapshot,
        workspace,
        common,
        args,
        observed_at,
    ))?;
    if !Ready.check(Readiness::exact(snapshot, &args.issue, &args.area))? {
        return Err(Stop {
            check: Ready,
            code: ErrorCode::Blocked,
        });
    }

    let (current_root, current) = Stability.check(saved_selection(common, args))?;
    if !Stability.check(root.same_directory(&current_root))?
        || !Stability.check(workspace.root.same_directory(&current.root))?
    {
        return Err(Stop {
            check: Stability,
            code: ErrorCode::ConcurrentChange,
        });
    }
    Stability.check(writes::require_clean(
        &mut snapshot.connection,
        &snapshot.commit,
    ))
}
