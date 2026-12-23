use clap::{Arg, ArgAction, ArgMatches, builder::OsStringValueParser};

use super::{Command, DoltArtifactCommand, IssueCommand, ProjectWrite};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
                .help("Select the assigned agent role"),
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

impl AgentRole {
    pub(crate) fn permits(self, command: &Command) -> bool {
        match command {
            // Local files confer no write authority. A mixed batch is checked
            // at each typed request before its preview or execution.
            Command::Draft(_)
            | Command::ProjectRead(_)
            | Command::Issue(
                IssueCommand::List(_)
                | IssueCommand::Show(_)
                | IssueCommand::Ready(_)
                | IssueCommand::Blocked(_),
            )
            | Command::DoltArtifact(DoltArtifactCommand::List(_) | DoltArtifactCommand::Show(_)) => {
                true
            }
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
            | Command::Directive(_)
            | Command::Bot(_)
            | Command::Context(_)
            | Command::Area(_)
            | Command::Resource(_)
            | Command::Workspace(_)
            | Command::Backup(_)
            | Command::Label(_)
            | Command::Conversation(_)
            | Command::ConversationList(_)
            | Command::ConversationImport(_)
            | Command::Operation(_)
            | Command::Validate(_) => false,
        }
    }

    fn project_write(self) -> bool {
        ProjectCaller::resolve(Some(self)).is_some()
    }

    pub(crate) fn issue_write(self) -> bool {
        self != Self::Drone
    }
}
