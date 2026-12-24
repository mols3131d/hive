//! Validate selectors and execute against a resolved, registered workspace.

use super::{conversation, issue_view, records};
use crate::cli::{
    AreaCommand, BotCommand, Command, CommonOptions, ContextCommand, ConversationCommand,
    DoltArtifactCommand, DoltTargetArgs, IssueCommand, OperationCommand,
};
use crate::diagnostics::{self, Stage};
use crate::dolt::{self, DoltFailure, DoltSuccess, ReadSource, artifact, issue};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config::{ScopeNeeds, resolve_records};
use crate::workspace::runtime::RuntimeTarget;

fn needs_inspection(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::AuthorityUnverified | ErrorCode::RuntimeUnavailable | ErrorCode::NotFound
    )
}

/// Require the journal's workspace ID under the runtime lock even if the
/// enrolled path now selects a different registered workspace.
pub(crate) fn issue_revision(
    root: &std::path::Path,
    workspace_id: &str,
    selector: &str,
) -> Result<issue::IssueRevision, HiveError> {
    diagnostics::stage(Stage::Validation);
    let selector = issue::parse_selector(selector)?;
    diagnostics::stage(Stage::Target);
    let selected = crate::workspace::config::resolve_explicit_records(root, None, None)?;
    diagnostics::stage(Stage::Operation);
    let source = ReadSource::Owned(
        &selected.workspace,
        RuntimeTarget::for_workspace(workspace_id),
    );
    issue::read_revision(&selector, source).map_err(|failure| {
        let mut error = failure.error;
        if needs_inspection(error.code) {
            selected.add_inspection(&mut error, None, None);
        }
        error
    })
}

pub(super) fn run(
    command: &Command,
    common: &CommonOptions,
    args: &DoltTargetArgs,
    area: Option<&str>,
    needs: ScopeNeeds,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    use DoltArtifactCommand::{Create, List, Show, Update};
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
    let target = RuntimeTarget::registered(args)
        .map_err(|error| DoltFailure::without_context(error.with_input("dolt_target", "cli")))?;
    let selected = resolve_records(common, area, needs).map_err(DoltFailure::without_context)?;
    diagnostics::stage(Stage::Operation);
    let workspace = &selected.workspace;
    let source = ReadSource::Owned(workspace, target);
    let selected_area = selected.area.as_deref();
    let project = selected.project.as_deref();
    let intersection = selected
        .area_ref()
        .zip(selected.project_ref())
        .map(|(area, project)| issue::list::Scope::AreaProject {
            area: area.id,
            project: project.id,
            area_source: area.source,
            project_source: project.source,
        });

    let result = match command {
        Command::Bot(BotCommand::Register(args)) => {
            dolt::bot::register::write_resolved(workspace, target, args)
                .map_err(DoltFailure::without_context)
        }
        Command::Bot(BotCommand::Retire(args)) => {
            dolt::bot::retire::write_resolved(workspace, target, args)
                .map_err(DoltFailure::without_context)
        }
        Command::Bot(BotCommand::Show {
            bot_id,
            asset_commit: Some(commit),
            ..
        }) => dolt::bot::show_soul_owned(workspace, target, bot_id, commit),
        Command::ConversationList(args) => {
            let bot = conversation::selector(args.bot.as_deref(), "--bot")?;
            let limit = conversation::limit(args)?;
            dolt::conversation::list_owned(workspace, target, args, bot, limit)
        }
        Command::ConversationImport(args) => {
            let bot = conversation::selector(args.bot.as_deref(), "--bot")?;
            dolt::conversation::import_owned(workspace, target, args, bot)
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
            let bot = conversation::selector(args.bot.as_deref(), "--bot")?;
            let id = conversation::selector(args.id.as_deref(), "--id")?;
            dolt::conversation::read_owned(workspace, target, bot, id, destination)
                .map_err(DoltFailure::without_context)
        }
        Command::Context(ContextCommand::Resolve(args)) => {
            dolt::context_resolve::resolve_registered(common, args, workspace, target)
        }
        Command::Operation(OperationCommand::Show(args)) => {
            dolt::operation::show_registered(common, args, workspace, target)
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
        command if let Some((args, view)) = issue_view(command) => issue::list::list_selected(
            args,
            common.project.as_ref(),
            view,
            source,
            intersection.filter(|_| !args.project_only),
        ),
        Command::IssueCreate(args) => issue::create::write_resolved(
            workspace,
            target,
            args,
            selected_area.expect("resolved Issue Area"),
        )
        .map_err(DoltFailure::without_context),
        Command::IssueUpdate(args) => issue::update::write_resolved(
            workspace,
            target,
            args,
            selected_area.expect("resolved Issue Area"),
        )
        .map_err(DoltFailure::without_context),
        Command::IssueNote(args) => issue::note::write_resolved(
            workspace,
            target,
            args,
            selected_area.expect("resolved Issue Area"),
        )
        .map_err(DoltFailure::without_context),
        Command::ProjectWrite(command) => {
            dolt::project::planning::write_resolved(workspace, target, command)
                .map_err(DoltFailure::without_context)
        }
        Command::Area(AreaCommand::Create(args)) => {
            dolt::area::create::write_resolved(workspace, target, args)
                .map_err(DoltFailure::without_context)
        }
        Command::IssueDependency(args, action) => {
            issue::dependency::write_resolved(workspace, target, args, *action)
                .map_err(DoltFailure::without_context)
        }
        Command::IssueParent(args) => issue::parent::write_resolved(workspace, target, args)
            .map_err(DoltFailure::without_context),
        Command::IssueTransition(command) => issue::transition::write_resolved(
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
}
