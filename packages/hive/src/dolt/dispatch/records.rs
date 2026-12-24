use crate::cli::{
    AreaCommand, BotCommand, Command, CommonOptions, DirectiveCommand, DoltTargetArgs,
    LabelCommand, ProjectRead, ResourceCommand,
};
use crate::workspace::config::ScopeNeeds;

#[cfg(target_os = "linux")]
use super::super::{
    DoltFailure, DoltSuccess, ReadSource, area, bot, directive, label, project, resource,
    validate_selected,
};

#[cfg(target_os = "linux")]
pub(super) fn preflight(command: &Command, common: &CommonOptions) -> Result<(), Box<DoltFailure>> {
    match command {
        Command::Bot(BotCommand::Show {
            bot_id,
            asset_commit,
            ..
        }) => {
            bot::check_id(bot_id)?;
            if let Some(commit) = asset_commit {
                bot::check_asset_commit(commit)?;
            }
            Ok(())
        }
        Command::Directive(DirectiveCommand::List {
            selection, page, ..
        }) => {
            directive::check_limit(page.limit)?;
            directive::Scope::parse(selection, common.project.as_ref())
                .map(|_| ())
                .map_err(DoltFailure::without_context)
        }
        Command::Directive(DirectiveCommand::Show { selection, id }) => {
            directive::check_id(id)?;
            directive::Scope::parse(selection, common.project.as_ref())
                .map(|_| ())
                .map_err(DoltFailure::without_context)
        }
        _ => Ok(()),
    }
}

pub(super) fn inputs<'a>(
    command: &'a Command,
    common: &CommonOptions,
) -> Option<(&'a DoltTargetArgs, Option<&'a str>, ScopeNeeds)> {
    let mut needs = ScopeNeeds::default();
    let (target, area) = match command {
        Command::ProjectRead(command) => {
            needs.project = matches!(command, ProjectRead::Show(args) if args.project_id.is_none())
                .then_some("the positional Project ID in project show PROJECT-ID");
            (command.target(), None)
        }
        Command::Area(AreaCommand::List(args)) => (&args.target, args.parent.as_deref()),
        Command::Area(AreaCommand::Tree(args)) => (&args.target, args.root.as_deref()),
        Command::Area(AreaCommand::Show(args)) => {
            needs.area = args
                .area
                .is_none()
                .then_some("the positional Area ID in area show ID");
            (&args.target, args.area.as_deref())
        }
        Command::Resource(ResourceCommand::List(args)) => {
            needs.area =
                (!args.all && args.area.is_none() && args.issue.is_none()).then_some("--area");
            (&args.target, args.area.as_deref())
        }
        Command::Resource(ResourceCommand::Show(args)) => (&args.target, None),
        Command::Label(LabelCommand::List(args)) => {
            needs.project = (!args.all
                && args.area.is_none()
                && args.issue.is_none()
                && common.project.is_none())
            .then_some("--project");
            (&args.target, args.area.as_deref())
        }
        Command::Directive(
            DirectiveCommand::List { selection, .. } | DirectiveCommand::Show { selection, .. },
        ) => (&selection.target, selection.area.as_deref()),
        Command::Bot(
            BotCommand::List { target, .. }
            | BotCommand::Show {
                target,
                asset_commit: None,
                ..
            },
        ) => (target, None),
        Command::Validate(args) => (&args.target, None),
        _ => return None,
    };
    Some((target, area, needs))
}

#[cfg(target_os = "linux")]
pub(super) fn explicit_project<'a>(
    command: &'a Command,
    common: &'a CommonOptions,
) -> Option<&'a str> {
    if let Command::ProjectRead(ProjectRead::Show(args)) = command {
        args.project_id.as_deref()
    } else {
        common.project.as_ref().map(|id| id.as_str())
    }
}

#[cfg(target_os = "linux")]
pub(super) fn read(
    command: &Command,
    common: &CommonOptions,
    area: Option<&str>,
    project: Option<&str>,
    source: ReadSource<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    match command {
        Command::ProjectRead(command) => project::read_selected(command, project, source),
        Command::Area(AreaCommand::List(args)) => area::list_selected(args, source),
        Command::Area(AreaCommand::Tree(args)) => area::tree_selected(args, source),
        Command::Area(AreaCommand::Show(args)) => {
            area::show_selected(args.area.as_deref().or(area), source)
        }
        Command::Resource(ResourceCommand::List(args)) => {
            resource::list_selected(args, area, source)
        }
        Command::Resource(ResourceCommand::Show(args)) => resource::show_selected(args, source),
        Command::Label(LabelCommand::List(args)) => label::list_selected(
            args,
            common.project.as_ref().map(|id| id.as_str()).or(project),
            source,
        ),
        Command::Directive(DirectiveCommand::List {
            selection,
            status,
            page,
            cursor,
        }) => directive::list_selected(
            selection,
            common.project.as_ref(),
            status.clone(),
            page.limit,
            cursor.as_deref(),
            source,
        ),
        Command::Directive(DirectiveCommand::Show { selection, id }) => {
            directive::show_selected(selection, common.project.as_ref(), id, source)
        }
        Command::Bot(BotCommand::List {
            status,
            page,
            cursor,
            ..
        }) => bot::list_selected(status.as_deref(), page.limit, cursor.as_deref(), source),
        Command::Bot(BotCommand::Show {
            bot_id,
            asset_commit: None,
            ..
        }) => bot::show_selected(bot_id, source),
        Command::Validate(_) => validate_selected(source),
        _ => unreachable!("only configured record reads are selected"),
    }
}
