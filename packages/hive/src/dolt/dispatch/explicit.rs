//! Commands using an explicit endpoint, without saved workspace resolution.

use crate::cli::{
    self, AreaCommand, BotCommand, Command, CommonOptions, ContextCommand, ConversationCommand,
    DirectiveCommand, DoltArtifactCommand, IssueCommand, ResourceCommand,
};
use crate::dolt::{self, DoltFailure, DoltSuccess};
use crate::error::{ErrorCode, HiveError};

pub(super) fn run(
    command: &Command,
    common: &CommonOptions,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    match command {
        Command::DoltArtifact(DoltArtifactCommand::List(args)) => dolt::artifact::list(args),
        Command::DoltArtifact(DoltArtifactCommand::Show(args)) => dolt::artifact::show(args),
        Command::DoltArtifact(DoltArtifactCommand::Create(args)) => {
            dolt::artifact::create(common, args)
        }
        Command::DoltArtifact(DoltArtifactCommand::Update(args)) => {
            dolt::artifact::update(common, args)
        }
        Command::Validate(args) => dolt::validate(args),
        Command::Operation(cli::OperationCommand::Show(args)) => {
            dolt::operation::show(common, args)
        }
        Command::Context(ContextCommand::Resolve(args)) => {
            dolt::context_resolve::resolve(common, args)
        }
        Command::Area(AreaCommand::List(args)) => dolt::area::list(args),
        Command::Area(AreaCommand::Tree(args)) => dolt::area::tree(args),
        Command::Area(AreaCommand::Show(args)) => dolt::area::show(args),
        Command::Area(AreaCommand::Create(args)) => dolt::area::create(common, args),
        Command::Label(cli::LabelCommand::List(args)) => {
            dolt::label::list(args, common.project.as_ref())
        }
        Command::Resource(ResourceCommand::List(args)) => dolt::resource::list(args),
        Command::Resource(ResourceCommand::Show(args)) => dolt::resource::show(args),
        Command::ProjectRead(args) => dolt::project::read(args),
        Command::ProjectWrite(args) => dolt::project::write(common, args),
        Command::Bot(BotCommand::Register(args)) => dolt::bot::register(common, args),
        Command::Bot(BotCommand::Retire(args)) => dolt::bot::retire(common, args),
        Command::Bot(BotCommand::List {
            target,
            status,
            page,
            cursor,
            ..
        }) => dolt::bot::list(target, status.as_deref(), page.limit, cursor.as_deref()),
        Command::Bot(BotCommand::Show {
            target,
            bot_id,
            asset_commit,
        }) => dolt::bot::show(
            target,
            bot_id,
            common.workspace.as_deref().zip(asset_commit.as_deref()),
        ),
        Command::Directive(DirectiveCommand::List {
            selection,
            status,
            page,
            cursor,
        }) => dolt::directive::list(
            selection,
            common.project.as_ref(),
            status.clone(),
            page.limit,
            cursor.as_deref(),
        ),
        Command::Directive(DirectiveCommand::Show { selection, id }) => {
            dolt::directive::show(selection, common.project.as_ref(), id)
        }
        Command::Issue(IssueCommand::Show(args)) => dolt::issue::show(args),
        Command::IssueNote(args) => dolt::issue::note::write(common, args),
        Command::IssueCreate(args) => dolt::issue::create::write(common, args),
        Command::IssueUpdate(args) => dolt::issue::update::write(common, args),
        Command::IssueDependency(args, action) => {
            dolt::issue::dependency::write(common, args, *action)
        }
        Command::IssueParent(args) => dolt::issue::parent::write(common, args),
        Command::ConversationImport(args) => super::conversation::import(common, args),
        Command::Conversation(ConversationCommand::Show(args)) => {
            super::conversation::read(common, args, None)
        }
        Command::Conversation(ConversationCommand::Export {
            selection,
            destination: Some(destination),
        }) => super::conversation::read(common, selection, Some(destination)),
        Command::ConversationList(args) => super::conversation::list(common, args),
        command if let Some((args, view)) = super::issue_view(command) => {
            dolt::issue::list(args, common.project.as_ref(), view)
        }
        _ => Err(dolt::DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "This operation is unavailable.",
        ))),
    }
}
