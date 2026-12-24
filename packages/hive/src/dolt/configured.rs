use crate::cli::ConversationCommand;
use crate::cli::{
    AreaCommand, BotCommand, Command, CommonOptions, ContextCommand, DoltArtifactCommand, Format,
    IssueCommand, IssueListArgs, IssueTransitionCommand, OperationCommand,
};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config::ScopeNeeds;
#[cfg(target_os = "linux")]
use crate::workspace::config::{record_output_preferences, resolve_records};
#[cfg(target_os = "linux")]
use crate::workspace::runtime::RuntimeTarget;

use super::{DoltFailure, DoltSuccess, IssueView};
#[cfg(target_os = "linux")]
use super::{ReadSource, artifact, issue, issue_list};

mod records;

enum Selection<'a> {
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
    fn uses_output_preferences(&self) -> bool {
        matches!(self, Self::Records(..) | Self::ExplicitRead)
    }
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
                return Some(Selection::Records(
                    &args.target,
                    None,
                    ScopeNeeds::default(),
                ));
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
                return Some(Selection::ExplicitTransition {
                    workspace,
                    area,
                    command: transition,
                });
            }
            return Some(Selection::Records(
                &args.target,
                args.area.as_deref(),
                ScopeNeeds {
                    area: Some("--area"),
                    project: None,
                },
            ));
        }
        _ => {
            let (target, area, needs) = record_inputs?;
            (target, area, needs, read)
        }
    };
    if explicit && explicit_target(args) {
        if !crate::local_path::development() {
            return None;
        }
        #[cfg(target_os = "linux")]
        if read {
            return Some(Selection::ExplicitRead);
        }
    }
    Some(Selection::Records(args, area, needs))
}

#[cfg(target_os = "linux")]
pub(crate) fn uses_output_preferences(command: &Command, common: &CommonOptions) -> bool {
    selection(command, common).is_some_and(|route| route.uses_output_preferences())
}

#[cfg(target_os = "linux")]
fn needs_inspection(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::AuthorityUnverified | ErrorCode::RuntimeUnavailable | ErrorCode::NotFound
    )
}

/// Read from the workspace owned by the sync journal. No CLI command or
/// saved work-root selection is involved.
#[cfg(target_os = "linux")]
pub(crate) fn issue_revision(
    root: &std::path::Path,
    selector: &str,
) -> Result<issue::IssueRevision, HiveError> {
    use crate::diagnostics::{self, Stage};
    diagnostics::stage(Stage::Validation);
    let selector = issue::parse_selector(selector)?;
    diagnostics::stage(Stage::Target);
    let selected = crate::workspace::config::resolve_explicit_records(root, None, None)?;
    diagnostics::stage(Stage::Operation);
    let source = ReadSource::Owned(&selected.workspace, RuntimeTarget::default());
    issue::read_revision(&selector, source).map_err(|failure| {
        let mut error = failure.error;
        if needs_inspection(error.code) {
            selected.add_inspection(&mut error, None, None);
        }
        error
    })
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

    #[cfg(target_os = "linux")]
    if selection.uses_output_preferences() {
        use crate::diagnostics::{self, Stage};
        diagnostics::stage(Stage::Configuration);
        if let Err(error) = record_output_preferences(common, format) {
            return Some(Err(DoltFailure::without_context(error)));
        }
        diagnostics::stage(Stage::Validation);
    }
    let (args, area, needs) = match selection {
        Selection::ExplicitTransition {
            workspace,
            area,
            command,
        } => {
            return Some(super::issue_transition::write_explicit(
                workspace, area, command,
            ));
        }
        // The explicit reader verifies the development launch by UUID.
        // Keep output preferences, but never resolve a saved workspace.
        #[cfg(target_os = "linux")]
        Selection::ExplicitRead => return None,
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
            return Some(Err(error));
        }
        let _ = (args, area, needs.area, needs.project, format);
        Some(Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "Work-root configuration requires Linux.",
        ))))
    }
    #[cfg(target_os = "linux")]
    Some((|| {
        use crate::diagnostics::{self, Stage};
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
            Command::IssueDependency(args, action) => {
                super::issue_dependency::write_resolved(workspace, target, args, *action)
                    .map_err(DoltFailure::without_context)
            }
            Command::IssueParent(args) => {
                super::issue_parent::write_resolved(workspace, target, args)
                    .map_err(DoltFailure::without_context)
            }
            Command::IssueTransition(command) => super::issue_transition::write_resolved(
                workspace,
                target,
                selected.area_ref().expect("resolved Issue Area"),
                command,
            ),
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
            let transition_area_mismatch = matches!(command, Command::IssueTransition(_))
                && matches!(failure.error.code, ErrorCode::InvalidArgument)
                && failure
                    .error
                    .input
                    .as_ref()
                    .is_some_and(|input| input.kind == "area");
            if needs_inspection(failure.error.code) || transition_area_mismatch {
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
