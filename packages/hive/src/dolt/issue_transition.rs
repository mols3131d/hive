//! Guarded Issue lifecycle transitions.

use crate::cli::{CommonOptions, IssueTransitionCommand};

use super::{DoltFailure, DoltSuccess};

pub(crate) fn write(
    common: &CommonOptions,
    command: &IssueTransitionCommand,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    #[cfg(target_os = "linux")]
    {
        linux::dispatch(linux::Selection::Explicit(common), command)
            .map_err(DoltFailure::without_context)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (common, command);
        unavailable()
    }
}

#[cfg(target_os = "linux")]
pub(super) fn write_resolved(
    workspace: &crate::workspace_config::Candidate,
    target: crate::workspace_runtime::RuntimeTarget<'_>,
    area: super::scope::ScopeRef<'_>,
    command: &IssueTransitionCommand,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    linux::dispatch(
        linux::Selection::Resolved {
            workspace,
            target,
            area,
        },
        command,
    )
    .map_err(DoltFailure::without_context)
}

#[cfg(not(target_os = "linux"))]
fn unavailable() -> Result<DoltSuccess, Box<DoltFailure>> {
    Err(DoltFailure::without_context(crate::error::HiveError::new(
        crate::error::ErrorCode::NotImplemented,
        "Issue transitions require a verified Linux workspace runtime.",
    )))
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use super::issue_readiness::Blocker;
#[cfg(target_os = "linux")]
pub(super) use linux::{Claim, Operation, Record, check_scope, verify_effect};
