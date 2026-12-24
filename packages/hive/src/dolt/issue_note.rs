//! A holder-scoped Issue note with a durable local commit intent.

#[cfg(any(test, target_os = "linux"))]
mod fingerprint;
#[cfg(target_os = "linux")]
mod receipt;

#[cfg(target_os = "linux")]
pub(super) use fingerprint::KIND;
#[cfg(target_os = "linux")]
pub(super) use receipt::{ScopedNote, check_scope, verify_effect};

use crate::cli::{CommonOptions, IssueNoteArgs};
use crate::error::{ErrorCode, HiveError};

use super::{DoltFailure, DoltSuccess};

pub(crate) const HOLDER_NOTE_KINDS: &[&str] = &["progress", "evidence", "handoff"];

pub(crate) fn write(
    common: &CommonOptions,
    args: &IssueNoteArgs,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    #[cfg(target_os = "linux")]
    {
        linux::write(common, args).map_err(DoltFailure::without_context)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (common, args);
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Issue note requires a verified Linux workspace runtime.",
        )))
    }
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub(super) use linux::write_resolved;
