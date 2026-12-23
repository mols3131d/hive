use clap::{Arg, ArgAction, ArgMatches, Args, builder::OsStringValueParser};

use super::{
    AreaCommand, Command, CommonArgs, ContextCommand, ContextRole, DoltArtifactCommand,
    IssueCommand, LabelCommand, ProjectWrite, ResourceCommand, WorkspaceAction, WorkspaceCommand,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AgentRole {
    Queen,
    Overlord,
    Drone,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ProjectCaller {
    Operator,
    Queen,
}

impl ProjectCaller {
    pub(super) fn resolve(role: Option<AgentRole>) -> Option<Self> {
        match role {
            None => Some(Self::Operator),
            Some(AgentRole::Queen) => Some(Self::Queen),
            Some(AgentRole::Overlord | AgentRole::Drone) => None,
        }
    }
}

pub(super) fn root_options(command: clap::Command) -> clap::Command {
    command
        .arg(
            Arg::new("agent")
                .long("agent")
                .action(ArgAction::Count)
                .help("Apply agent operation restrictions (defaults to Drone)"),
        )
        .arg(
            Arg::new("agent-role")
                .long("agent-role")
                .value_name("ROLE")
                .value_parser(OsStringValueParser::new())
                .action(ArgAction::Append)
                .help("Select an assigned role (queen or overlord)"),
        )
}

pub(super) fn resolve(root: &ArgMatches) -> Result<Option<AgentRole>, &'static str> {
    let marker = root.get_count("agent");
    let mut roles = root
        .get_many::<std::ffi::OsString>("agent-role")
        .into_iter()
        .flatten();
    let explicit = roles.next();
    if marker > 1 || roles.next().is_some() {
        return Err("Supply --agent and --agent-role at most once each.");
    }
    if marker == 0 {
        return if explicit.is_some() {
            Err("--agent-role requires --agent.")
        } else {
            Ok(None)
        };
    }
    match explicit {
        None => Ok(Some(AgentRole::Drone)),
        Some(role) if role == "queen" => Ok(Some(AgentRole::Queen)),
        Some(role) if role == "overlord" => Ok(Some(AgentRole::Overlord)),
        Some(_) => Err("--agent-role must be queen or overlord."),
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
    let Some(role) = root.ok().and_then(|m| resolve(&m).ok().flatten()) else {
        return cli;
    };
    cli.mut_subcommands(|domain| {
        let name = domain.get_name().to_owned();
        let domain = match name.as_str() {
            "area" if role == AgentRole::Queen => domain.about("Inspect and create Areas."),
            "issue" if role.issue_write() => domain.about("Inspect and manage Issues."),
            "project" if !role.project_write() => domain.about("Inspect Projects."),
            "area" | "artifact" | "context" | "directive" | "draft" | "issue" | "label"
            | "project" | "resource" => domain,
            "workspace" if role == AgentRole::Queen => {
                domain.about("Inspect workspace health and status.")
            }
            "operation" | "validate" if role == AgentRole::Queen => domain,
            _ => return unavailable(domain),
        };
        domain.mut_subcommands(|action| {
            let available = match (name.as_str(), action.get_name()) {
                ("area", "create") => role == AgentRole::Queen,
                ("project", "create" | "set-slug" | "add-issue") => role.project_write(),
                ("issue", "list" | "show" | "ready" | "blocked") => true,
                ("issue", _) => role.issue_write(),
                ("workspace", action) => matches!(action, "status" | "doctor"),
                _ => true,
            };
            let action = if name == "draft" && action.get_name() == "apply" {
                action.mut_arg("item", |arg| arg.value_name("REQUEST_UUID[=EVIDENCE_FILE]"))
            } else if name == "context" && action.get_name() == "resolve" {
                action
                    .mut_arg("role", |arg| {
                        arg.hide_possible_values(true).help(match role {
                            AgentRole::Queen => {
                                "Use queen or select a registered Queen with --bot."
                            }
                            AgentRole::Overlord => "Use overlord for this assignment.",
                            AgentRole::Drone => "Use drone for this assignment.",
                        })
                    })
                    .mut_arg("bot", |arg| arg.hide(role != AgentRole::Queen))
            } else if role != AgentRole::Queen
                && matches!(name.as_str(), "resource" | "label")
                && action.get_name() == "list"
            {
                action.mut_arg("all", |arg| arg.hide(true))
            } else {
                action
            };
            let action = super::review::agent_options(&name, action);
            if available {
                action
            } else {
                unavailable(action)
            }
        })
    })
}

fn unavailable(command: clap::Command) -> clap::Command {
    command
        .hide(true)
        .override_help("This operation is unavailable to the selected agent role.")
        .mut_subcommands(unavailable)
}

impl Command {
    pub(super) fn assign_role(&mut self, role: Option<AgentRole>) {
        let review = match self {
            Self::DoltArtifact(DoltArtifactCommand::Create(args)) => &mut args.review,
            Self::DoltArtifact(DoltArtifactCommand::Update(args)) => &mut args.review,
            Self::Area(AreaCommand::Create(args)) => {
                args.review.role = role;
                args.direct |= args.review.routine_role() == Some(AgentRole::Queen);
                return;
            }
            Self::IssueParent(args) => {
                args.role = role;
                return;
            }
            Self::IssueDependency(args, _) => {
                args.role = role;
                return;
            }
            Self::IssueCreate(args) => &mut args.review,
            Self::IssueUpdate(args) => &mut args.review,
            Self::IssueNote(args) => &mut args.review,
            Self::IssueSelect(args) => &mut args.review,
            Self::IssueClaim(args) => &mut args.transition.review,
            Self::IssueCancel(args) | Self::IssueReopen(args) => &mut args.transition.review,
            Self::IssueRelease(args, false) => &mut args.stopped.claim_args.transition.review,
            Self::IssueSubmit(args) => &mut args.stopped.claim_args.transition.review,
            Self::IssueSubmitEpic(args) => &mut args.transition.review,
            Self::IssueRequestChanges(args) => &mut args.transition.review,
            Self::IssueAccept(args) => &mut args.review.transition.review,
            _ => return,
        };
        review.role = role;
    }
}

impl AgentRole {
    #[cfg(target_os = "linux")]
    pub(crate) fn authorization_ref(self) -> &'static str {
        match self {
            Self::Queen => "routine:queen",
            Self::Overlord => "routine:overlord",
            Self::Drone => "routine:drone",
        }
    }

    pub(crate) fn permits(self, command: &Command) -> bool {
        match command {
            // Local files confer no write authority. A mixed batch is checked
            // at each typed request before its preview or execution.
            Command::Draft(_)
            | Command::ProjectRead(_)
            | Command::Area(AreaCommand::List(_) | AreaCommand::Show(_) | AreaCommand::Tree(_))
            | Command::Directive(_)
            | Command::Resource(ResourceCommand::Show(_))
            | Command::Issue(
                IssueCommand::List(_)
                | IssueCommand::Show(_)
                | IssueCommand::Ready(_)
                | IssueCommand::Blocked(_),
            )
            | Command::DoltArtifact(DoltArtifactCommand::List(_) | DoltArtifactCommand::Show(_)) => {
                true
            }
            Command::Area(AreaCommand::Create(args)) => {
                self == Self::Queen && args.review.permits_agent()
            }
            Command::Context(ContextCommand::Resolve(args)) => {
                let assigned = match self {
                    Self::Queen => ContextRole::Queen,
                    Self::Overlord => ContextRole::Overlord,
                    Self::Drone => ContextRole::Drone,
                };
                args.role.is_none_or(|role| role == assigned)
                    && (args.bot.is_none() || self == Self::Queen)
            }
            Command::Resource(ResourceCommand::List(args)) => !args.all || self == Self::Queen,
            Command::Label(LabelCommand::List(args)) => !args.all || self == Self::Queen,
            Command::Operation(_)
            | Command::Validate(_)
            | Command::Workspace(
                WorkspaceAction::Doctor { .. }
                | WorkspaceAction::Runtime(WorkspaceCommand::Status(_)),
            ) => self == Self::Queen,
            Command::DoltArtifact(DoltArtifactCommand::Create(args)) => args.review.permits_agent(),
            Command::DoltArtifact(DoltArtifactCommand::Update(args)) => args.review.permits_agent(),
            Command::ProjectWrite(ProjectWrite::Create(args)) => {
                self.project_write() && args.review.permits_agent()
            }
            Command::ProjectWrite(ProjectWrite::SetSlug(_)) => self.project_write(),
            Command::ProjectWrite(ProjectWrite::AddIssue(args)) => {
                self.project_write() && self.issue_write() && args.review.permits_agent()
            }
            Command::IssueNote(args) => self.issue_write() && args.review.permits_agent(),
            Command::IssueCreate(args) => self.issue_write() && args.review.permits_agent(),
            Command::IssueUpdate(args) => self.issue_write() && args.review.permits_agent(),
            Command::IssueSelect(_)
            | Command::IssueClaim(_)
            | Command::IssueCancel(_)
            | Command::IssueReopen(_)
            | Command::IssueRelease(..)
            | Command::IssueSubmit(_)
            | Command::IssueSubmitEpic(_)
            | Command::IssueRequestChanges(_)
            | Command::IssueAccept(_) => {
                self.issue_write()
                    && command
                        .issue_transition_args()
                        .is_some_and(|args| args.review.permits_agent())
            }
            Command::IssueDependency(..) | Command::IssueParent(_) => self.issue_write(),
            #[cfg(target_os = "linux")]
            Command::Dev(_) | Command::Sync(_) => false,
            Command::Upgrade { .. }
            | Command::Config(_)
            | Command::Bot(_)
            | Command::Workspace(_)
            | Command::Backup(_)
            | Command::Conversation(_)
            | Command::ConversationList(_)
            | Command::ConversationImport(_) => false,
        }
    }

    fn project_write(self) -> bool {
        ProjectCaller::resolve(Some(self)).is_some()
    }

    pub(crate) fn issue_write(self) -> bool {
        self != Self::Drone
    }
}
