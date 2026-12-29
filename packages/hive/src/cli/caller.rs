//! The invocation selects a caller. Actor and scope belong to each request.
use clap::{Arg, ArgAction, ArgMatches, Args};

use super::{
    AreaCommand, Command, CommonArgs, ContextCommand, DoltArtifactCommand, LabelCommand,
    ProjectWrite, ResourceCommand, WorkspaceAction, WorkspaceCommand,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Caller {
    #[default]
    Operator,
    Agent,
}

pub(super) fn root_options(command: clap::Command) -> clap::Command {
    command.arg(
        Arg::new("agent")
            .long("agent")
            .action(ArgAction::SetTrue)
            .help("Use agent operations and routine writes within the assigned scope"),
    )
}

pub(super) fn resolve(root: &ArgMatches) -> Caller {
    if root.get_flag("agent") {
        Caller::Agent
    } else {
        Caller::Operator
    }
}

// Clap renders help before it returns the matches. Read just the root options
// to tailor help and required arguments. Only strict matches reach dispatch.
pub(super) fn configure(cli: clap::Command, args: &[std::ffi::OsString]) -> clap::Command {
    if !args.iter().any(|arg| arg == "--agent") {
        return cli;
    }
    let root = root_options(CommonArgs::augment_args(clap::Command::new("hive")))
        .disable_help_flag(true)
        .allow_external_subcommands(true)
        .ignore_errors(true)
        .try_get_matches_from(args);
    if !root.is_ok_and(|m| resolve(&m) == Caller::Agent) {
        return cli;
    }
    cli.mut_subcommands(|domain| {
        let name = domain.get_name().to_owned();
        let domain = match name.as_str() {
            "area" => domain.about("Inspect and create Areas."),
            "issue" => domain.about("Inspect and manage Issues."),
            "workspace" => domain.about("Inspect workspace health and status."),
            "artifact" | "context" | "directive" | "draft" | "label" | "operation" | "project"
            | "resource" | "validate" => domain,
            _ => return unavailable(domain),
        };
        domain.mut_subcommands(|action| {
            let action = match (name.as_str(), action.get_name()) {
                ("workspace", "status" | "doctor") => action,
                ("workspace", _) => return unavailable(action),
                ("draft", "apply") => {
                    action.mut_arg("item", |arg| arg.value_name("REQUEST_UUID[=EVIDENCE_FILE]"))
                }
                ("context", "resolve") => action.mut_arg("bot", |arg| arg.hide(true)),
                ("resource" | "label", "list") => action.mut_arg("all", |arg| arg.hide(true)),
                _ => action,
            };
            super::review::agent_options(&name, action)
        })
    })
}

fn unavailable(command: clap::Command) -> clap::Command {
    command
        .hide(true)
        .override_help("This operation is unavailable to agents.")
        .mut_subcommands(unavailable)
}

impl Command {
    // Bind each writer at the same boundary that enforces agent restrictions.
    // No draft or request field can select the caller.
    pub(crate) fn bind_caller(&mut self, caller: Caller) -> bool {
        let operator = caller == Caller::Operator;
        let review = match self {
            Self::ProjectWrite(ProjectWrite::Create(args)) => &mut args.review,
            Self::ProjectWrite(ProjectWrite::AddIssue(args)) => &mut args.review,
            Self::DoltArtifact(DoltArtifactCommand::Create(args)) => &mut args.review,
            Self::DoltArtifact(DoltArtifactCommand::Update(args)) => &mut args.review,
            Self::Area(AreaCommand::Create(args)) => &mut args.review,
            Self::IssueParent(args) => {
                args.caller = caller;
                return true;
            }
            Self::IssueDependency(args, _) => {
                args.caller = caller;
                return true;
            }
            Self::IssueCreate(args) => &mut args.review,
            Self::IssueUpdate(args) => &mut args.review,
            Self::IssueNote(args) => &mut args.review,
            Self::IssueTransition(transition) => transition.review_mut(),
            // Draft files are data. Each write goes through its typed writer.
            Self::Draft(_)
            | Self::ProjectRead(_)
            | Self::Area(AreaCommand::List(_) | AreaCommand::Show(_) | AreaCommand::Tree(_))
            | Self::Directive(_)
            | Self::Resource(ResourceCommand::Show(_))
            | Self::Issue(_)
            | Self::DoltArtifact(DoltArtifactCommand::List(_) | DoltArtifactCommand::Show(_))
            | Self::Operation(_)
            | Self::Validate(_)
            | Self::Workspace(
                WorkspaceAction::Doctor { .. }
                | WorkspaceAction::Runtime(WorkspaceCommand::Status(_)),
            )
            | Self::ProjectWrite(ProjectWrite::SetSlug(_)) => return true,
            Self::Context(ContextCommand::Resolve(args)) => return operator || args.bot.is_none(),
            Self::Resource(ResourceCommand::List(args)) => return operator || !args.all,
            Self::Label(LabelCommand::List(args)) => return operator || !args.all,
            #[cfg(target_os = "linux")]
            Self::Dev(_) | Self::Sync(_) => return operator,
            Self::Upgrade { .. }
            | Self::Config(_)
            | Self::Bot(_)
            | Self::Workspace(_)
            | Self::Backup(_)
            | Self::Conversation(_)
            | Self::ConversationList(_)
            | Self::ConversationImport(_) => return operator,
        };
        review.caller = caller;
        operator || review.permits_agent()
    }
}
