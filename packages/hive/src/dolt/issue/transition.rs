//! Guarded Issue lifecycle transitions.

use crate::cli::IssueTransitionCommand;
use crate::dolt::{DoltFailure, DoltSuccess};

pub(in crate::dolt) fn write_explicit(
    workspace: &std::path::Path,
    area: &str,
    command: &IssueTransitionCommand,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    #[cfg(target_os = "linux")]
    {
        linux::dispatch(linux::Selection::Explicit { workspace, area }, command)
            .map_err(DoltFailure::without_context)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (workspace, area, command);
        unavailable()
    }
}

#[cfg(target_os = "linux")]
pub(in crate::dolt) fn write_resolved(
    workspace: &crate::workspace::config::Candidate,
    target: crate::workspace::runtime::RuntimeTarget<'_>,
    area: crate::dolt::scope::ScopeRef<'_>,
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
pub(crate) use super::readiness::Blocker;
#[cfg(target_os = "linux")]
pub(in crate::dolt) use linux::{Claim, Operation, Record, check_scope, verify_effect};
