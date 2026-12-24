//! Route record operations to an explicit endpoint or a registered workspace.

mod conversation;
mod explicit;
mod records;
#[cfg(target_os = "linux")]
mod registered;
mod selection;

use super::{
    DoltFailure, DoltSuccess,
    issue::{self, IssueView},
};
#[cfg(not(target_os = "linux"))]
use crate::cli::BotCommand;
use crate::cli::{Command, CommonOptions, Format, IssueCommand, IssueListArgs};
#[cfg(not(target_os = "linux"))]
use crate::error::{ErrorCode, HiveError};
#[cfg(target_os = "linux")]
use crate::workspace::config::record_output_preferences;
#[cfg(target_os = "linux")]
pub(crate) use registered::issue_revision;
use selection::{Selection, select};

fn issue_view(command: &Command) -> Option<(&IssueListArgs, IssueView)> {
    match command {
        Command::Issue(IssueCommand::List(args)) => Some((args, IssueView::List)),
        Command::Issue(IssueCommand::Ready(args)) => Some((args, IssueView::Ready)),
        Command::Issue(IssueCommand::Blocked(args)) => Some((args, IssueView::Blocked)),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn uses_output_preferences(command: &Command, common: &CommonOptions) -> bool {
    select(command, common).uses_output_preferences()
}

/// Resolve presentation preferences only for routes that use the local configuration.
pub(crate) fn dispatch(
    command: &Command,
    common: &CommonOptions,
    format: &mut Format,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let selection = select(command, common);

    #[cfg(target_os = "linux")]
    if selection.uses_output_preferences() {
        use crate::diagnostics::{self, Stage};
        diagnostics::stage(Stage::Configuration);
        record_output_preferences(common, format).map_err(DoltFailure::without_context)?;
        diagnostics::stage(Stage::Validation);
    }
    let (args, area, needs) = match selection {
        Selection::Explicit => return explicit::run(command, common),
        Selection::ExplicitTransition {
            workspace,
            area,
            command,
        } => {
            return issue::transition::write_explicit(workspace, area, command);
        }
        // The explicit reader verifies the development launch by UUID.
        // Keep output preferences, but never resolve a saved workspace.
        #[cfg(target_os = "linux")]
        Selection::ExplicitRead => return explicit::run(command, common),
        Selection::Records(args, area, needs) => (args, area, needs),
    };
    #[cfg(not(target_os = "linux"))]
    {
        if let Command::Bot(BotCommand::Show {
            bot_id,
            asset_commit: Some(_),
            ..
        }) = command
            && let Err(error) = super::bot::check_id(bot_id)
        {
            return Err(error);
        }
        let _ = (args, area, needs.area, needs.project, format);
        Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Work-root configuration requires Linux.",
        )))
    }
    #[cfg(target_os = "linux")]
    registered::run(command, common, args, area, needs)
}
