//! Issue creation and proof of its committed counter allocation.

use crate::cli::{CommonOptions, IssueCreateArgs};
use crate::dolt::{DoltFailure, DoltSuccess};
use crate::error::{ErrorCode, HiveError};

pub(crate) fn write(
    common: &CommonOptions,
    args: &IssueCreateArgs,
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
            "Task create requires a verified Linux workspace runtime.",
        )))
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(in crate::dolt) use linux::{CreateResult, KIND, check_scope, verify_effect};

#[cfg(target_os = "linux")]
pub(in crate::dolt) use linux::{Input, require_storage, write_resolved};
