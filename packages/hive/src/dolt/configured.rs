use crate::cli::ConversationCommand;
use crate::cli::{
    AreaCommand, BotCommand, Command, CommonOptions, ContextCommand, DoltArtifactCommand, Format,
    IssueCommand, IssueListArgs, OperationCommand,
};
use crate::error::ErrorCode;
#[cfg(not(target_os = "linux"))]
use crate::error::HiveError;
use crate::workspace_config::ScopeNeeds;
#[cfg(target_os = "linux")]
use crate::workspace_config::{record_output_preferences, resolve_records};
#[cfg(target_os = "linux")]
use crate::workspace_runtime::RuntimeTarget;

use super::{DoltFailure, DoltSuccess, IssueView};
#[cfg(target_os = "linux")]
use super::{ReadSource, artifact, issue, issue_list};

mod records;

enum Selection<'a> {
    Records(&'a crate::cli::DoltTargetArgs, Option<&'a str>, ScopeNeeds),
    #[cfg(target_os = "linux")]
    ExplicitIssues(&'a IssueListArgs, IssueView),
}

fn issue_view(command: &Command) -> Option<(&IssueListArgs, IssueView)> {
    match command {
        Command::Issue(IssueCommand::List(args)) => Some((args, IssueView::List)),
        Command::Issue(IssueCommand::Ready(args)) => Some((args, IssueView::Ready)),
        Command::Issue(IssueCommand::Blocked(args)) => Some((args, IssueView::Blocked)),
        _ => None,
    }
}

fn selection<'a>(command: &'a Command, common: &'a CommonOptions) -> Option<Selection<'a>> {
    use DoltArtifactCommand::{Create, List, Show, Update};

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
        command if let Some((args, view)) = issue_view(command) => {
            let scoped = args.all || args.area.is_some() || common.project.is_some();
            if scoped && args.target.has_all() && common.work_root.is_none() {
                if read {
                    // Apply development output preferences without resolving saved
                    // scopes. The explicit reader verifies the launch by UUID.
                    #[cfg(target_os = "linux")]
                    if crate::local_path::development() {
                        return Some(Selection::ExplicitIssues(args, view));
                    }
                    #[cfg(not(target_os = "linux"))]
                    let _ = view;
                    return None;
                }
                if crate::local_path::development()
                    && (args.area.is_none() || common.project.is_none())
                {
                    // Resolve only the named root. A complete single-scope query
                    // must not acquire the other half of a saved intersection.
                    return Some(Selection::Records(
                        &args.target,
                        None,
                        ScopeNeeds::default(),
                    ));
                }
            }
            (
                &args.target,
                args.area.as_deref(),
                ScopeNeeds {
                    area: (!args.all && !args.project_only).then_some("--area"),
                    project: (!args.all).then_some("--project"),
                },
                false,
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
        command if let Some(args) = command.issue_transition_args() => (
            &args.target,
            args.area.as_deref(),
            ScopeNeeds {
                area: Some("--area"),
                project: None,
            },
            write && args.area.is_some(),
        ),
        _ => {
            let (target, area, needs) = record_inputs?;
            (target, area, needs, read)
        }
    };
    (crate::local_path::development()
        || !(explicit && args.has_all() && common.work_root.is_none()))
    .then_some(Selection::Records(args, area, needs))
}

#[cfg(target_os = "linux")]
pub(crate) fn uses_registered_route(command: &Command, common: &CommonOptions) -> bool {
    selection(command, common).is_some()
}

/// Fully specified existing invocations retain their previous connection
/// model. A work root or an omitted selector opts into registered resolution.
pub(crate) fn dispatch(
    command: &Command,
    common: &CommonOptions,
    format: &mut Format,
) -> Option<Result<DoltSuccess, Box<DoltFailure>>> {
    let selection = selection(command, common)?;
    #[cfg(target_os = "linux")]
    use DoltArtifactCommand::{Create, List, Show, Update};

    #[cfg(not(target_os = "linux"))]
    {
        if let Command::Bot(BotCommand::Show {
            bot_id,
            asset_commit: Some(_),
            ..
        }) = command
            && let Err(error) = super::bot::check_id(bot_id)
        {
            return Some(Err(error));
        }
        let Selection::Records(args, area, needs) = selection;
        let _ = (args, area, needs.area, needs.project, format);
        Some(Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Work-root configuration requires Linux.",
        ))))
    }
    #[cfg(target_os = "linux")]
    Some((|| {
        use crate::diagnostics::{self, Stage};
        diagnostics::stage(Stage::Configuration);
        record_output_preferences(common, format).map_err(DoltFailure::without_context)?;
        diagnostics::stage(Stage::Validation);
        let (args, area, needs) = match selection {
            Selection::ExplicitIssues(args, view) => {
                return issue_list::list(args, common.project.as_ref(), view);
            }
            Selection::Records(args, area, needs) => (args, area, needs),
        };
        if let Command::DoltArtifact(List(args)) = command {
            artifact::validate_list(args).map_err(DoltFailure::without_context)?;
        }
        if let Command::DoltArtifact(Show(args)) = command {
            artifact::validate_show(args).map_err(DoltFailure::without_context)?;
        }
        if let Command::Issue(IssueCommand::Show(args)) = command {
            issue::parse_selector(&args.issue).map_err(DoltFailure::without_context)?;
        }
        records::preflight(command, common)?;
        diagnostics::stage(Stage::Target);
        let target = RuntimeTarget::registered(args).map_err(|error| {
            DoltFailure::without_context(error.with_input("dolt_target", "cli"))
        })?;
        let selected =
            resolve_records(common, area, needs).map_err(DoltFailure::without_context)?;
        diagnostics::stage(Stage::Operation);
        let workspace = &selected.workspace;
        let source = ReadSource::Owned(workspace, target);
        let selected_area = selected.area.as_deref();
        let project = selected.project.as_deref();
        let intersection =
            selected
                .area_ref()
                .zip(selected.project_ref())
                .map(|(area, project)| issue_list::Scope::AreaProject {
                    area: area.id,
                    project: project.id,
                    area_source: area.source,
                    project_source: project.source,
                });

        let result = match command {
            Command::Bot(BotCommand::Register(args)) => {
                super::bot::register::write_resolved(workspace, target, args)
                    .map_err(DoltFailure::without_context)
            }
            Command::Bot(BotCommand::Retire(args)) => {
                super::bot::retire::write_resolved(workspace, target, args)
                    .map_err(DoltFailure::without_context)
            }
            Command::Bot(BotCommand::Show {
                bot_id,
                asset_commit: Some(commit),
                ..
            }) => super::bot::show_soul_owned(workspace, target, bot_id, commit),
            Command::ConversationList(args) => {
                let bot = super::conversation_selector(args.bot.as_deref(), "--bot")?;
                let limit = super::conversation_limit(args)?;
                super::conversation::list_owned(workspace, target, args, bot, limit)
            }
            Command::ConversationImport(args) => {
                let bot = super::conversation_selector(args.bot.as_deref(), "--bot")?;
                super::conversation::import_owned(workspace, target, args, bot)
                    .map_err(DoltFailure::without_context)
            }
            Command::Conversation(command) => {
                let (args, destination) = match command {
                    ConversationCommand::Show(args) => (args, None),
                    ConversationCommand::Export {
                        selection,
                        destination,
                    } => (selection, destination.as_deref()),
                };
                let bot = super::conversation_selector(args.bot.as_deref(), "--bot")?;
                let id = super::conversation_selector(args.id.as_deref(), "--id")?;
                super::conversation::read_owned(workspace, target, bot, id, destination)
                    .map_err(DoltFailure::without_context)
            }
            Command::Context(ContextCommand::Resolve(args)) => {
                super::context_resolve::resolve_registered(common, args, workspace, target)
            }
            Command::Operation(OperationCommand::Show(args)) => {
                super::operation::show_registered(common, args, workspace, target)
            }
            Command::DoltArtifact(List(args)) => {
                let scope = args.scope.clone().unwrap_or_else(|| {
                    format!(
                        "project:{}",
                        project.expect("resolved Artifact list Project")
                    )
                });
                artifact::list_selected(args, &scope, source)
            }
            Command::DoltArtifact(Show(args)) => artifact::show_selected(args, source),
            Command::DoltArtifact(Create(args)) => {
                artifact::create::write_resolved(workspace, target, args, selected_area)
                    .map_err(DoltFailure::without_context)
            }
            Command::DoltArtifact(Update(args)) => {
                artifact::update::write_resolved(workspace, target, args, args.area.as_deref())
                    .map_err(DoltFailure::without_context)
            }
            Command::Issue(IssueCommand::Show(args)) => issue::show_selected(args, source),
            command if let Some((args, view)) = issue_view(command) => issue_list::list_selected(
                args,
                common.project.as_ref(),
                view,
                source,
                intersection.filter(|_| !args.project_only),
            ),
            Command::IssueCreate(args) => super::issue_create::write_resolved(
                workspace,
                target,
                args,
                selected_area.expect("resolved Issue Area"),
            )
            .map_err(DoltFailure::without_context),
            Command::IssueUpdate(args) => super::issue_update::write_resolved(
                workspace,
                target,
                args,
                selected_area.expect("resolved Issue Area"),
            )
            .map_err(DoltFailure::without_context),
            Command::IssueNote(args) => super::issue_note::write_resolved(
                workspace,
                target,
                args,
                selected_area.expect("resolved Issue Area"),
            )
            .map_err(DoltFailure::without_context),
            Command::ProjectWrite(command) => {
                super::project::planning::write_resolved(workspace, target, command)
                    .map_err(DoltFailure::without_context)
            }
            Command::Area(AreaCommand::Create(args)) => {
                super::area::create::write_resolved(workspace, target, args)
                    .map_err(DoltFailure::without_context)
            }
            Command::IssueDependency(args, add) => {
                super::issue_dependency::write_resolved(workspace, target, args, *add)
                    .map_err(DoltFailure::without_context)
            }
            Command::IssueParent(args) => {
                super::issue_parent::write_resolved(workspace, target, args)
                    .map_err(DoltFailure::without_context)
            }
            command if command.issue_transition_args().is_some() => {
                super::issue_transition::write_resolved(
                    workspace,
                    target,
                    selected.area_ref().expect("resolved Issue Area"),
                    command,
                )
            }
            _ => records::read(command, common, selected_area, project, source),
        };
        result.map_err(|mut failure| {
            if matches!(failure.error.code, ErrorCode::NotFound)
                && failure.error.input.is_none()
                && let Some((_, _, needs)) = records::inputs(command, common)
            {
                let scope = if needs.area.is_some() {
                    selected.area_ref().map(|scope| ("area", scope.source))
                } else {
                    selected
                        .project_ref()
                        .map(|scope| ("project", scope.source))
                };
                if let Some((kind, source)) = scope {
                    failure.error.input = Some(Box::new(crate::error::ErrorInput { kind, source }));
                }
            }
            let transition_area_mismatch = command.issue_transition_args().is_some()
                && matches!(failure.error.code, ErrorCode::InvalidArgument)
                && failure
                    .error
                    .input
                    .as_ref()
                    .is_some_and(|input| input.kind == "area");
            if matches!(
                failure.error.code,
                ErrorCode::AuthorityUnverified
                    | ErrorCode::RuntimeUnavailable
                    | ErrorCode::NotFound
            ) || transition_area_mismatch
            {
                selected.add_inspection(
                    &mut failure.error,
                    area,
                    records::explicit_project(command, common),
                );
            }
            failure
        })
    })())
}
