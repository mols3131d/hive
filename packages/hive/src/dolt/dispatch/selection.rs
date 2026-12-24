//! Choose the endpoint and required scope without resolving local configuration.

use super::{issue_view, records};
use crate::cli::{
    AreaCommand, BotCommand, Command, CommonOptions, ContextCommand, ConversationCommand,
    DoltArtifactCommand, IssueCommand, IssueTransitionCommand, OperationCommand,
};
use crate::workspace::config::ScopeNeeds;

pub(super) enum Selection<'a> {
    Explicit,
    Records(&'a crate::cli::DoltTargetArgs, Option<&'a str>, ScopeNeeds),
    #[cfg(target_os = "linux")]
    ExplicitRead,
    ExplicitTransition {
        workspace: &'a std::path::Path,
        area: &'a str,
        command: &'a IssueTransitionCommand,
    },
}

#[cfg(target_os = "linux")]
impl Selection<'_> {
    pub(super) fn uses_output_preferences(&self) -> bool {
        matches!(self, Self::Records(..) | Self::ExplicitRead)
    }
}

pub(super) fn select<'a>(command: &'a Command, common: &'a CommonOptions) -> Selection<'a> {
    use DoltArtifactCommand::{Create, List, Show, Update};

    let explicit_target =
        |args: &crate::cli::DoltTargetArgs| args.has_all() && common.work_root.is_none();
    let read = common.workspace.is_none();
    let write = !read;
    let record_inputs = records::inputs(command, common);
    let (args, area, needs, explicit) = match command {
        Command::DoltArtifact(List(args)) => (
            &args.target,
            None,
            ScopeNeeds {
                project: (args.scope.is_none()).then_some("--project"),
                area: None,
            },
            read && args.scope.is_some(),
        ),
        Command::DoltArtifact(Show(args)) => (&args.target, None, ScopeNeeds::default(), read),
        Command::DoltArtifact(Create(args)) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds {
                area: (args.area.is_some() || args.if_match.is_some()).then_some("--area"),
                project: None,
            },
            write,
        ),
        Command::DoltArtifact(Update(args)) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds::default(),
            write,
        ),
        Command::Issue(IssueCommand::Show(args)) => {
            (&args.target, None, ScopeNeeds::default(), read)
        }
        command if let Some((args, _)) = issue_view(command) => {
            let scoped = args.all || args.area.is_some() || common.project.is_some();
            if crate::local_path::development()
                && common.workspace.is_some()
                && common.work_root.is_none()
                && scoped
                && args.target.has_all()
                && (args.area.is_none() || common.project.is_none())
            {
                // Resolve only the named root. A complete single-scope query
                // must not acquire the other half of a saved intersection.
                return Selection::Records(&args.target, None, ScopeNeeds::default());
            }
            (
                &args.target,
                args.area.as_deref(),
                ScopeNeeds {
                    area: (!args.all && !args.project_only).then_some("--area"),
                    project: (!args.all).then_some("--project"),
                },
                read && scoped,
            )
        }
        Command::IssueCreate(args) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds {
                area: Some("--area"),
                project: None,
            },
            write && args.area.is_some(),
        ),
        Command::IssueUpdate(args) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds {
                area: Some("--area"),
                project: None,
            },
            write && args.area.is_some(),
        ),
        Command::IssueNote(args) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds {
                area: Some("--area"),
                project: None,
            },
            write && args.area.is_some(),
        ),
        Command::ProjectWrite(command) => (
            &command.request().target,
            None,
            ScopeNeeds::default(),
            write,
        ),
        Command::Bot(BotCommand::Register(args)) => {
            (&args.target, None, ScopeNeeds::default(), write)
        }
        Command::Bot(BotCommand::Retire(args)) => {
            (&args.target, None, ScopeNeeds::default(), write)
        }
        Command::Bot(BotCommand::Show {
            target,
            asset_commit: Some(_),
            ..
        }) => (target, None, ScopeNeeds::default(), write),
        Command::ConversationList(args) => (&args.target, None, ScopeNeeds::default(), write),
        Command::ConversationImport(args) => (&args.target, None, ScopeNeeds::default(), write),
        Command::Conversation(
            ConversationCommand::Show(args)
            | ConversationCommand::Export {
                selection: args, ..
            },
        ) => (&args.target, None, ScopeNeeds::default(), write),
        Command::Context(ContextCommand::Resolve(args)) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds::default(),
            common.workspace.is_some(),
        ),
        Command::Operation(OperationCommand::Show(args)) => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds::default(),
            common.workspace.is_some(),
        ),
        Command::Area(AreaCommand::Create(args)) => {
            (&args.target, None, ScopeNeeds::default(), write)
        }
        Command::IssueDependency(args, _) => (&args.target, None, ScopeNeeds::default(), write),
        Command::IssueParent(args) => (&args.target, None, ScopeNeeds::default(), write),
        Command::IssueTransition(transition) => {
            let args = transition.args();
            if let (Some(workspace), Some(area)) =
                (common.workspace.as_deref(), args.area.as_deref())
                && explicit_target(&args.target)
                && !crate::local_path::development()
            {
                return Selection::ExplicitTransition {
                    workspace,
                    area,
                    command: transition,
                };
            }
            return Selection::Records(
                &args.target,
                args.area.as_deref(),
                ScopeNeeds {
                    area: Some("--area"),
                    project: None,
                },
            );
        }
        _ => {
            let Some((target, area, needs)) = record_inputs else {
                return Selection::Explicit;
            };
            (target, area, needs, read)
        }
    };
    if explicit && explicit_target(args) {
        if !crate::local_path::development() {
            return Selection::Explicit;
        }
        #[cfg(target_os = "linux")]
        if read {
            return Selection::ExplicitRead;
        }
    }
    Selection::Records(args, area, needs)
}
