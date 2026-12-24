mod cli;
mod config_file;
mod config_git;
mod diagnostics;
mod dolt;
mod error;
mod local_path;
mod output;
#[cfg(target_os = "linux")]
mod sync;
mod upgrade;
#[cfg(target_os = "linux")]
mod workspace_backup;
mod workspace_config;
mod workspace_doctor;
mod workspace_init;
mod workspace_restore;
#[cfg(target_os = "linux")]
mod workspace_runtime;
#[cfg(unix)]
mod workspace_state;
mod workspace_status;

use std::io::Write;
use std::process::ExitCode;

use cli::{
    AreaCommand, BotCommand, Command, ConfigCommand, ContextCommand, ConversationCommand,
    DirectiveCommand, DoltArtifactCommand, Invocation, IssueCommand, ParseFailure, ResourceCommand,
    WorkspaceAction, WorkspaceCommand,
};
use diagnostics::Stage;
use error::{ErrorCode, HiveError};

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if !local_path::development()
        && let Some(status) = upgrade::cargo_supervisor()
    {
        return status;
    }
    diagnostics::start();
    match cli::parse() {
        Ok(invocation) => dispatch(invocation),
        Err(ParseFailure::Display(output)) => {
            let written = output.print().is_ok();
            diagnostics::finish(None, None, written);
            if written {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(ParseFailure::Invalid {
            format,
            command,
            message,
        }) => output::failure(
            format,
            command.as_deref(),
            None,
            HiveError::new(ErrorCode::InvalidArgument, message),
        ),
    }
}

fn dispatch(invocation: Invocation) -> ExitCode {
    let name = &invocation.command_name;
    let format = invocation.common.format.unwrap_or_default();
    diagnostics::authorize(invocation.role);
    if let Some(role) = invocation.role
        && !role.permits(&invocation.command)
    {
        #[cfg(target_os = "linux")]
        let format = denied_format(&invocation, format);
        return output::failure(
            format,
            Some(name),
            None,
            HiveError::new(
                ErrorCode::Unauthorized,
                "This operation is unavailable to the selected agent role.",
            ),
        );
    }
    #[cfg(target_os = "linux")]
    if let Command::Dev(cli::DevCommand::Capability) = &invocation.command {
        return if writeln!(std::io::stdout().lock(), "hive-dev/2").is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    #[cfg(target_os = "linux")]
    if local_path::development()
        && matches!(
            invocation.command,
            Command::Upgrade { .. } | Command::Sync(_)
        )
    {
        return output::failure(
            format,
            Some(name),
            None,
            HiveError::new(
                ErrorCode::Unauthorized,
                "Installation upgrades and authority transfers are unavailable in hive-dev.",
            ),
        );
    }
    #[cfg(unix)]
    // If an older binary appeared after launch, the operator must still be
    // able to stop our server. Explicit selectors bypass all config defaults.
    if !(matches!(
        invocation.command,
        Command::Workspace(WorkspaceAction::Runtime(WorkspaceCommand::Stop))
    ) && invocation.common.workspace.is_some()
        && invocation.common.format.is_some())
        && let Err(error) = local_path::check_layout()
    {
        return output::failure(format, Some(name), None, error);
    }
    diagnostics::stage(Stage::Operation);
    #[cfg(target_os = "linux")]
    if let Command::Dev(cli::DevCommand::Import { source, target }) = &invocation.command {
        return match workspace_restore::import(source, target) {
            Ok(data) => {
                let status = output::success(format, name, None, &data);
                if status != ExitCode::SUCCESS {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "error: The development copy was published and registered, but its \
                         success response could not be written. Check hive-dev workspace status \
                         --workspace <target> before retrying."
                    );
                }
                status
            }
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    #[cfg(target_os = "linux")]
    if let Command::Draft(command) = &invocation.command {
        let mut format = format;
        let result = dolt::draft::run(command, &invocation.common, invocation.role, &mut format);
        return finish_dolt(format, name, result);
    }
    #[cfg(target_os = "linux")]
    if let Command::Sync(command) = &invocation.command {
        return match sync::run(command, &invocation.common) {
            Ok(data) => output::success(format, name, None, &data),
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    if let Command::Upgrade { use_standard_build } = invocation.command {
        return match upgrade::run(use_standard_build) {
            Ok(data) => output::success(format, name, None, &data),
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    if let Command::Backup(command) = &invocation.command {
        #[cfg(target_os = "linux")]
        let mut format = format;
        let result = match command {
            cli::BackupCommand::Create {
                destination,
                include_conversations,
            } => {
                #[cfg(target_os = "linux")]
                {
                    workspace_runtime::backup(
                        &invocation.common,
                        destination,
                        *include_conversations,
                        &mut format,
                    )
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = (destination, include_conversations);
                    Err(HiveError::new(
                        ErrorCode::NotImplemented,
                        "Backup creation is supported only on Linux.",
                    ))
                }
            }
            cli::BackupCommand::Restore {
                source,
                target,
                include_conversations,
            } => workspace_restore::run(source, target, *include_conversations),
        };
        return match result {
            Ok(data) => {
                let status = output::success(format, name, None, &data);
                if status != ExitCode::SUCCESS {
                    let published = match command {
                        cli::BackupCommand::Create { .. } => "backup",
                        cli::BackupCommand::Restore { .. } => "restored workspace",
                    };
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "error: The {published} was published, but its success response could not be written."
                    );
                }
                status
            }
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    if let Command::Workspace(action) = &invocation.command {
        let (format, result) = match action {
            WorkspaceAction::Init {
                target,
                register_runtime,
            } => (format, workspace_init::run(target, *register_runtime)),
            WorkspaceAction::Doctor { target, endpoint } => {
                workspace_doctor::observe(&invocation.common, target.as_deref(), endpoint)
            }
            WorkspaceAction::Readiness(args) => {
                #[cfg(target_os = "linux")]
                return match dolt::readiness::observe(&invocation.common, args) {
                    Ok(data) => output::success(format, name, None, &data),
                    Err(failure) => {
                        output::failure(format, Some(name), failure.context.as_ref(), failure.error)
                    }
                };
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = args;
                    (
                        format,
                        Err(HiveError::new(
                            ErrorCode::NotImplemented,
                            "Workspace readiness requires the owned Linux runtime.",
                        )),
                    )
                }
            }
            WorkspaceAction::Runtime(WorkspaceCommand::Status(target)) => {
                workspace_status::observe(&invocation.common, target)
            }
            WorkspaceAction::Runtime(command) => {
                #[cfg(target_os = "linux")]
                let mut format = format;
                #[cfg(target_os = "linux")]
                let result = workspace_runtime::run(
                    &invocation.common,
                    command,
                    &mut format,
                    |bytes, id, nonce| {
                        let pending = dolt::writes::Pending::read(bytes, id, nonce)?;
                        Ok(move |snapshot: &mut dolt::Snapshot| pending.resolve(snapshot))
                    },
                );
                #[cfg(not(target_os = "linux"))]
                let result = {
                    let _ = command;
                    Err(HiveError::new(
                        ErrorCode::NotImplemented,
                        "Workspace lifecycle is available only on Linux.",
                    ))
                };
                (format, result)
            }
        };
        return match result {
            Ok(data) => output::success(format, name, None, &data),
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    if let Command::Config(command) = &invocation.command {
        diagnostics::stage(Stage::Configuration);
        let (format, result) = match command {
            ConfigCommand::Show(args) => workspace_config::show(&invocation.common, args),
            ConfigCommand::Setup(args) => workspace_config::setup(&invocation.common, args),
            ConfigCommand::Export(args) => workspace_config::export(&invocation.common, args),
        };
        return match result {
            Ok(data) => output::success(format, name, None, &data),
            Err(error) => output::failure(format, Some(name), None, error),
        };
    }
    let mut format = format;
    if let Some(result) =
        dolt::configured::dispatch(&invocation.command, &invocation.common, &mut format)
    {
        return finish_dolt(format, name, result);
    }
    let result = match invocation.command {
        Command::DoltArtifact(DoltArtifactCommand::List(args)) => dolt::artifact::list(&args),
        Command::DoltArtifact(DoltArtifactCommand::Show(args)) => dolt::artifact::show(&args),
        Command::DoltArtifact(DoltArtifactCommand::Create(args)) => {
            dolt::artifact::create(&invocation.common, &args)
        }
        Command::DoltArtifact(DoltArtifactCommand::Update(args)) => {
            dolt::artifact::update(&invocation.common, &args)
        }
        Command::Validate(args) => dolt::validate(&args),
        Command::Operation(cli::OperationCommand::Show(args)) => {
            dolt::operation::show(&invocation.common, &args)
        }
        Command::Context(ContextCommand::Resolve(args)) => {
            dolt::context_resolve::resolve(&invocation.common, &args)
        }
        Command::Area(AreaCommand::List(args)) => dolt::area::list(&args),
        Command::Area(AreaCommand::Tree(args)) => dolt::area::tree(&args),
        Command::Area(AreaCommand::Show(args)) => dolt::area::show(&args),
        Command::Area(AreaCommand::Create(args)) => dolt::area::create(&invocation.common, &args),
        Command::Label(cli::LabelCommand::List(args)) => {
            dolt::label::list(&args, invocation.common.project.as_ref())
        }
        Command::Resource(ResourceCommand::List(args)) => dolt::resource::list(&args),
        Command::Resource(ResourceCommand::Show(args)) => dolt::resource::show(&args),
        Command::ProjectRead(args) => dolt::project_read(&args),
        Command::ProjectWrite(args) => dolt::project_write(&invocation.common, &args),
        Command::Bot(BotCommand::Register(args)) => dolt::bot::register(&invocation.common, &args),
        Command::Bot(BotCommand::Retire(args)) => dolt::bot::retire(&invocation.common, &args),
        Command::Bot(BotCommand::List {
            target,
            status,
            page,
            cursor,
            ..
        }) => dolt::bot::list(&target, status.as_deref(), page.limit, cursor.as_deref()),
        Command::Bot(BotCommand::Show {
            target,
            bot_id,
            asset_commit,
        }) => dolt::bot::show(
            &target,
            &bot_id,
            invocation
                .common
                .workspace
                .as_deref()
                .zip(asset_commit.as_deref()),
        ),
        Command::Directive(DirectiveCommand::List {
            selection,
            status,
            page,
            cursor,
        }) => dolt::directive::list(
            &selection,
            invocation.common.project.as_ref(),
            status,
            page.limit,
            cursor.as_deref(),
        ),
        Command::Directive(DirectiveCommand::Show { selection, id }) => {
            dolt::directive::show(&selection, invocation.common.project.as_ref(), &id)
        }
        Command::Issue(IssueCommand::Show(args)) => dolt::issue_show(&args),
        Command::IssueNote(args) => dolt::issue_note::write(&invocation.common, &args),
        Command::IssueCreate(args) => dolt::issue_create::write(&invocation.common, &args),
        Command::IssueUpdate(args) => dolt::issue_update::write(&invocation.common, &args),
        command @ (Command::IssueSelect(_)
        | Command::IssueClaim(_)
        | Command::IssueCancel(_)
        | Command::IssueReopen(_)
        | Command::IssueRelease(_, _)
        | Command::IssueSubmit(_)
        | Command::IssueSubmitEpic(_)
        | Command::IssueRequestChanges(_)
        | Command::IssueAccept(_)) => dolt::issue_transition::write(&invocation.common, &command),
        Command::IssueDependency(args, action) => {
            dolt::issue_dependency::write(&invocation.common, &args, action)
        }
        Command::IssueParent(args) => dolt::issue_parent::write(&invocation.common, &args),
        Command::ConversationImport(args) => dolt::conversation_import(&invocation.common, &args),
        Command::Conversation(ConversationCommand::Show(args)) => {
            dolt::conversation_read(&invocation.common, &args, None)
        }
        Command::Conversation(ConversationCommand::Export {
            selection,
            destination: Some(destination),
        }) => dolt::conversation_read(&invocation.common, &selection, Some(&destination)),
        Command::ConversationList(args) => dolt::conversation_list(&invocation.common, &args),
        Command::Issue(IssueCommand::List(args)) => dolt::issue_list(
            &args,
            invocation.common.project.as_ref(),
            dolt::IssueView::List,
        ),
        Command::Issue(IssueCommand::Ready(args)) => dolt::issue_list(
            &args,
            invocation.common.project.as_ref(),
            dolt::IssueView::Ready,
        ),
        Command::Issue(IssueCommand::Blocked(args)) => dolt::issue_list(
            &args,
            invocation.common.project.as_ref(),
            dolt::IssueView::Blocked,
        ),
        _ => Err(dolt::DoltFailure::without_context(HiveError::new(
            ErrorCode::NotImplemented,
            "This operation is unavailable.",
        ))),
    };
    finish_dolt(format, name, result)
}

#[cfg(target_os = "linux")]
fn denied_format(invocation: &Invocation, mut format: cli::Format) -> cli::Format {
    if matches!(
        invocation.command,
        Command::Config(_)
            | Command::Workspace(
                WorkspaceAction::Runtime(_) | WorkspaceAction::Doctor { target: None, .. }
            )
            | Command::Backup(cli::BackupCommand::Create { .. })
    ) || dolt::configured::uses_registered_route(&invocation.command, &invocation.common)
    {
        // Only presentation preferences are consulted. Authorization failures
        // never resolve a workspace, open a database, or publish local state.
        let _ = workspace_config::record_output_preferences(&invocation.common, &mut format);
    }
    format
}

fn finish_dolt(
    format: cli::Format,
    name: &str,
    result: Result<dolt::DoltSuccess, Box<dolt::DoltFailure>>,
) -> ExitCode {
    match result {
        Ok(report) => {
            let status = output::success(format, name, Some(&report.context), &report.data);
            if status != ExitCode::SUCCESS {
                let mut stderr = std::io::stderr().lock();
                match name {
                    "conversation export" => {
                        let _ = writeln!(
                            stderr,
                            "error: The conversation export was published, but its success response could not be written."
                        );
                    }
                    "conversation import" => {
                        let _ = writeln!(
                            stderr,
                            "error: Conversation {} for Queen {} was published, but its success response could not be written.",
                            report.data["conversation_id"], report.data["bot_id"],
                        );
                    }
                    _ => {}
                }
            }
            status
        }
        Err(failure) => {
            output::failure(format, Some(name), failure.context.as_ref(), failure.error)
        }
    }
}
