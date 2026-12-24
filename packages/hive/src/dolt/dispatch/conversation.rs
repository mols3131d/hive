//! Conversation selectors and platform-specific explicit operations.

use std::ffi::OsStr;
use std::path::Path;

use crate::cli::{
    CommonOptions, ConversationImportArgs, ConversationListArgs, ConversationSelectionArgs,
};
#[cfg(unix)]
use crate::dolt::conversation;
use crate::dolt::{DoltFailure, DoltSuccess, is_uuid_v7};
use crate::error::{ErrorCode, HiveError};

pub(super) fn import(
    common: &CommonOptions,
    args: &ConversationImportArgs,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let bot_id = selector(args.bot.as_deref(), "--bot")?;
    #[cfg(target_os = "linux")]
    {
        conversation::import(common, args, bot_id).map_err(DoltFailure::without_context)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (common, bot_id, &args.title, &args.session_ref);
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Conversation import is unavailable on this platform.",
        )))
    }
}

pub(super) fn read(
    common: &CommonOptions,
    args: &ConversationSelectionArgs,
    destination: Option<&Path>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let bot_id = selector(args.bot.as_deref(), "--bot")?;
    let conversation_id = selector(args.id.as_deref(), "--id")?;
    #[cfg(unix)]
    {
        conversation::read(common, args, bot_id, conversation_id, destination)
            .map_err(DoltFailure::without_context)
    }
    #[cfg(not(unix))]
    {
        let _ = (common, bot_id, conversation_id);
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            if destination.is_some() {
                "Conversation export is unavailable on this platform."
            } else {
                "Conversation inspection is unavailable on this platform."
            },
        )))
    }
}

pub(super) fn list(
    common: &CommonOptions,
    args: &ConversationListArgs,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let bot_id = selector(args.bot.as_deref(), "--bot")?;
    let limit = limit(args)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        conversation::list(common, args, bot_id, limit)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (common, bot_id, limit, &args.cursor);
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Conversation listing is unavailable on this platform.",
        )))
    }
}

pub(super) fn limit(args: &ConversationListArgs) -> Result<usize, Box<DoltFailure>> {
    args.limit
        .parse::<usize>()
        .ok()
        .filter(|limit| (1..=100).contains(limit))
        .ok_or_else(|| {
            DoltFailure::without_context(HiveError::new(
                ErrorCode::InvalidArgument,
                "Use a page size between 1 and 100.",
            ))
        })
}

pub(super) fn selector<'a>(
    value: Option<&'a OsStr>,
    flag: &str,
) -> Result<&'a str, Box<DoltFailure>> {
    value
        .and_then(OsStr::to_str)
        .filter(|id| is_uuid_v7(id))
        .ok_or_else(|| {
            DoltFailure::without_context(HiveError::new(
                ErrorCode::InvalidArgument,
                format!("Supply {flag} as a canonical lowercase UUIDv7."),
            ))
        })
}
