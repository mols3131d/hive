mod area;
mod artifact;
mod bot;
mod config;
mod context;
mod conversation;
mod directive;
pub(crate) mod draft;
mod issue;
mod label;
mod operation;
mod project;
mod recovery;
mod resource;
mod review;
mod role;
mod workspace;

use std::ffi::OsString;
use std::path::PathBuf;
use std::str::FromStr;

use clap::{
    ArgAction, ArgMatches, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum,
    builder::{StringValueParser, TypedValueParser},
    error::ErrorKind,
    parser::ValueSource,
    value_parser,
};

pub(crate) use area::{AreaCommand, AreaCreateArgs, AreaListArgs, AreaShowArgs, AreaTreeArgs};
pub(crate) use artifact::{
    ArtifactCreateArgs, ArtifactListArgs, ArtifactShowArgs, ArtifactUpdateArgs, DoltArtifactCommand,
};
pub(crate) use bot::{BotCommand, BotRegisterArgs, BotRetireArgs};
pub(crate) use config::{
    ConfigCommand, ConfigExportArgs, ConfigScope, ConfigSetupArgs, ConfigShowArgs,
};
#[cfg(unix)]
pub(crate) use config::{ConfigScopeArgs, TaskSchemaArgs};
pub(crate) use context::{ContextCommand, ContextResolveArgs, ContextRole, MAX_CONTEXT_ARTIFACTS};
pub(crate) use conversation::{
    ConversationCommand, ConversationImportArgs, ConversationListArgs, ConversationSelectionArgs,
};
pub(crate) use directive::{DirectiveCommand, DirectiveSelection, DirectiveStatus};
pub(crate) use issue::{
    DependencyAction, IssueCommand, IssueCreateArgs, IssueDependencyArgs, IssueListArgs,
    IssueNoteArgs, IssueParentArgs, IssueShowArgs, IssueTransitionCommand, IssueUpdateArgs,
};
#[cfg(target_os = "linux")]
pub(crate) use issue::{
    IssueAcceptArgs, IssueReleaseArgs, IssueReviewArgs, IssueStopArgs, IssueSubmitArgs,
    IssueSubmitEpicArgs, IssueTransitionArgs,
};
pub(crate) use label::{LabelCommand, LabelListArgs};
#[cfg(target_os = "linux")]
pub(crate) use operation::PlanningOperation;
pub(crate) use operation::{OperationCommand, OperationShowArgs};
#[cfg(target_os = "linux")]
pub(crate) use project::ProjectAddIssueArgs;
pub(crate) use project::{ProjectRead, ProjectWrite};
pub(crate) use resource::{ResourceCommand, ResourceListArgs, ResourceShowArgs};
#[cfg(target_os = "linux")]
pub(crate) use review::Decision as ReviewDecision;
pub(crate) use review::WriteReview;
pub(crate) use role::AgentRole;
#[cfg(target_os = "linux")]
pub(crate) use role::ProjectCaller;
pub(crate) use workspace::{BackupCommand, ValidateArgs, WorkspaceAction, WorkspaceCommand};
#[cfg(target_os = "linux")]
pub(crate) use workspace::{DevCommand, ReadinessArgs};

pub(crate) struct Invocation {
    pub(crate) role: Option<AgentRole>,
    pub(crate) common: CommonOptions,
    pub(crate) command: Command,
    pub(crate) command_name: String,
}

pub(crate) enum ParseFailure {
    Display(clap::Error),
    Invalid {
        format: Format,
        command: Option<String>,
        message: String,
    },
}

#[derive(Parser)]
#[command(name = "hive", version, about = "Inspect and manage a Hive workspace")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum)]
pub(crate) enum Format {
    #[default]
    Text,
    Json,
}

impl Format {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
        }
    }
}

#[derive(Args)]
struct CommonArgs {
    /// Select the Hive workspace.
    #[arg(long, value_name = "PATH")]
    workspace: Vec<PathBuf>,
    /// Select the enclosing work root for configuration, drafts and other supported commands.
    #[arg(long, value_name = "PATH")]
    work_root: Vec<PathBuf>,
    /// Select a Project.
    #[arg(long, value_name = "ID")]
    project: Vec<ProjectId>,
    /// Set the output format.
    #[arg(long, value_enum)]
    format: Vec<Format>,
    /// Use JSON output.
    #[arg(long, action = ArgAction::SetTrue, overrides_with = "json")]
    json: bool,
}

pub(crate) struct CommonOptions {
    pub(crate) workspace: Option<PathBuf>,
    pub(crate) work_root: Option<PathBuf>,
    pub(crate) project: Option<ProjectId>,
    pub(crate) format: Option<Format>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectId {
    Ordinary(String),
}

impl ProjectId {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Ordinary(id) => id,
        }
    }
}

impl FromStr for ProjectId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        parse_slug(value).map(Self::Ordinary)
    }
}

fn parse_slug(value: &str) -> Result<String, &'static str> {
    if is_slug(value) {
        Ok(value.to_owned())
    } else {
        Err("expected a lowercase kebab-case identifier")
    }
}

pub(crate) fn is_slug(value: &str) -> bool {
    value.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

#[derive(Args)]
pub(crate) struct ListArgs {
    #[arg(long, default_value_t = 25, value_parser = value_parser!(u32).range(1..=500))]
    pub(crate) limit: u32,
}

#[derive(Args, Default)]
pub(crate) struct DoltTargetArgs {
    /// Expected identity of the local Dolt workspace.
    #[arg(long, value_name = "UUID")]
    pub(crate) workspace_id: Option<String>,
    /// Explicit local Dolt database name.
    #[arg(long, value_name = "NAME")]
    pub(crate) database: Option<String>,
    /// Explicit local Dolt SQL Server port.
    #[arg(long, value_name = "PORT", allow_negative_numbers = true)]
    pub(crate) port: Option<OsString>,
}

impl DoltTargetArgs {
    pub(crate) fn has_any(&self) -> bool {
        self.workspace_id.is_some() || self.database.is_some() || self.port.is_some()
    }

    pub(crate) fn has_all(&self) -> bool {
        self.workspace_id.is_some() && self.database.is_some() && self.port.is_some()
    }
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Check launcher compatibility or import a backup into development.
    #[cfg(target_os = "linux")]
    #[command(subcommand)]
    Dev(DevCommand),
    /// Hand off an entire stopped workspace between paired installations (operator only).
    #[cfg(target_os = "linux")]
    #[command(subcommand)]
    Sync(crate::sync::SyncCommand),
    /// Upgrade a tracked Cargo Git branch installation (operator only).
    Upgrade {
        /// Consent to Hive's standard Cargo build procedure.
        #[arg(long)]
        use_standard_build: bool,
    },
    /// Inspect workspace configuration and its provenance.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Draft, inspect and apply worktree Issue and Artifact files.
    ///
    /// An operator connects the work root. Agents use --agent (Drone by default).
    /// Agents need an assigned Overlord or Queen role to preview or apply Issue
    /// writes and new Issue links. A Drone can edit an Issue-linked Artifact body.
    ///
    /// Renaming a Markdown file within its folder preserves the request ID.
    /// Removing a file leaves the Hive record intact.
    #[command(subcommand)]
    Draft(draft::DraftCommand),
    #[command(skip)]
    ProjectRead(ProjectRead),
    #[command(skip)]
    ProjectWrite(ProjectWrite),
    #[command(skip)]
    DoltArtifact(DoltArtifactCommand),
    /// List or read directives.
    #[command(subcommand)]
    Directive(DirectiveCommand),
    /// List or inspect registered Queens.
    #[command(subcommand)]
    Bot(BotCommand),
    /// Resolve the selected workspace context.
    #[command(subcommand)]
    Context(ContextCommand),
    /// Inspect Areas.
    #[command(subcommand)]
    Area(AreaCommand),
    /// Inspect Issues.
    #[command(subcommand)]
    Issue(IssueCommand),
    #[command(skip)]
    IssueNote(IssueNoteArgs),
    #[command(skip)]
    IssueCreate(IssueCreateArgs),
    #[command(skip)]
    IssueUpdate(IssueUpdateArgs),
    #[command(skip)]
    IssueTransition(IssueTransitionCommand),
    #[command(skip)]
    IssueDependency(IssueDependencyArgs, DependencyAction),
    #[command(skip)]
    IssueParent(IssueParentArgs),
    #[command(skip)]
    Resource(ResourceCommand),
    #[command(skip)]
    Workspace(WorkspaceAction),
    #[command(skip)]
    Backup(BackupCommand),
    #[command(skip)]
    Label(LabelCommand),
    /// Inspect preserved Queen conversations.
    #[command(subcommand)]
    Conversation(ConversationCommand),
    #[command(skip)]
    ConversationList(ConversationListArgs),
    #[command(skip)]
    ConversationImport(ConversationImportArgs),
    #[command(skip)]
    Operation(OperationCommand),
    /// Validate workspace records.
    Validate(ValidateArgs),
}

fn command_tree() -> clap::Command {
    let cli = role::root_options(CommonArgs::augment_args(
        Cli::command().mut_subcommands(add_leaf_options),
    ));
    let cli = issue::add_commands(cli);
    let cli = bot::add_commands(cli);
    let cli = project::add_commands(cli);
    let cli = conversation::add_commands(cli);
    let cli = artifact::add_commands(cli);
    cli.subcommand(
        WorkspaceAction::augment_subcommands(
            clap::Command::new("workspace").about("Initialize, inspect, or operate a workspace."),
        )
        .subcommand_required(true)
        .mut_subcommands(add_leaf_options),
    )
    .subcommand(
        BackupCommand::augment_subcommands(
            clap::Command::new("backup").about("Create or restore a local workspace backup."),
        )
        .subcommand_required(true)
        .mut_subcommands(add_leaf_options),
    )
    .subcommand(
        ResourceCommand::augment_subcommands(
            clap::Command::new("resource").about("Inspect committed Resources."),
        )
        .subcommand_required(true)
        .mut_subcommands(add_leaf_options),
    )
    .subcommand(
        LabelCommand::augment_subcommands(
            clap::Command::new("label").about("List committed Labels."),
        )
        .subcommand_required(true)
        .mut_subcommands(add_leaf_options),
    )
    .subcommand(
        OperationCommand::augment_subcommands(
            clap::Command::new("operation").about("Inspect durable request outcomes."),
        )
        .subcommand_required(true)
        .mut_subcommands(add_leaf_options),
    )
    .mut_subcommands(review::configure)
}

pub(crate) fn parse() -> Result<Invocation, ParseFailure> {
    parse_args(std::env::args_os().collect())
}

pub(crate) fn parse_args(args: Vec<std::ffi::OsString>) -> Result<Invocation, ParseFailure> {
    // Global clap arguments propagate values across levels. Separate declarations
    // retain every occurrence at the root and at the selected leaf.
    let mut cli = role::configure(command_tree(), &args);
    if let Some(result) = artifact::parse(&cli, &args) {
        return result;
    }
    if let Some(result) = conversation::parse(&cli, &args) {
        return result;
    }
    if let Some(result) = project::parse(&cli, &args) {
        return result;
    }
    let mut config_error_matches = None;
    let parsed = cli.clone().try_get_matches_from(&args).or_else(|error| {
        (error.kind() == ErrorKind::ValueValidation)
            .then(|| issue::retry_query(&cli, &args))
            .flatten()
            .map(Ok)
            .or_else(|| config::retry_show(&cli, &args, &mut config_error_matches))
            .unwrap_or(Err(error))
    });
    let matches = match parsed {
        Ok(matches) => matches,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            return Err(ParseFailure::Display(error));
        }
        Err(error) => {
            let partial = recovery::partial_matches(&cli, &args, &error, config_error_matches);
            let root = partial.as_ref();
            let matched = root.and_then(|args| matched_leaf(&cli, args));
            let leaf = matched.as_ref().map(|(_, args)| *args);
            let format = requested_format(root, leaf);

            return Err(invalid_parse(
                &mut cli,
                root,
                matched.map(|(name, _)| name),
                format,
                error.kind(),
            ));
        }
    };

    let matched = matched_leaf(&cli, &matches);
    let leaf = matched.as_ref().map(|(_, args)| *args);
    let format = requested_format(Some(&matches), leaf);

    let (command_name, leaf) = matched.ok_or_else(|| ParseFailure::Invalid {
        format,
        command: None,
        message: "A command is required.".to_owned(),
    })?;
    if command_name == "area show"
        && !leaf.contains_id("area")
        && ["workspace_id", "database", "port"]
            .into_iter()
            .all(|id| leaf.contains_id(id))
        && ["workspace", "work_root"].into_iter().all(|id| {
            matches.value_source(id) != Some(ValueSource::CommandLine)
                && leaf.value_source(id) != Some(ValueSource::CommandLine)
        })
    {
        // The positional is optional only for configured lookup. Preserve the
        // explicit parse diagnostic before resolving or validating other selectors.
        let mut explicit_usage = cli.mut_subcommand("area", |area| {
            area.mut_subcommand("show", |show| {
                show.mut_arg("area", |arg| arg.required(true))
            })
        });
        return Err(invalid_parse(
            &mut explicit_usage,
            Some(&matches),
            Some(command_name),
            format,
            ErrorKind::MissingRequiredArgument,
        ));
    }
    parse_invocation(&matches, leaf, command_name, format)
}

// Only strict matches reach this point. Recovery probes select the diagnostic
// envelope and must return their original parse error before building a command.
fn parse_invocation(
    matches: &ArgMatches,
    leaf: &ArgMatches,
    command_name: String,
    format: Format,
) -> Result<Invocation, ParseFailure> {
    let parsed = || -> Result<_, &'static str> {
        if let Some(("context", context)) = matches.subcommand()
            && context.subcommand().is_some()
            && ["workspace", "project", "format", "json"]
                .into_iter()
                .any(|id| context.value_source(id) == Some(ValueSource::CommandLine))
        {
            return Err("Supply common options before context or after resolve.");
        }
        let common = decode_args::<CommonArgs>(matches)?.resolve(decode_args(leaf)?)?;
        let mut command = parse_command(matches, leaf)?;
        command.validate_before_role(&common)?;
        let role = role::resolve(matches)?;
        command.assign_role(role);
        if let Command::IssueTransition(transition) = &command
            && transition.args().review.evidence_file.is_none()
            && transition.args().review.routine_role().is_none()
            && review::inline_command(matches).is_none()
        {
            return Err("This Issue transition requires --evidence-file.");
        }
        command.validate(&common)?;
        Ok((common, command, role))
    };
    match parsed() {
        Ok((common, command, role)) => Ok(Invocation {
            role,
            common,
            command,
            command_name,
        }),
        Err(message) => Err(ParseFailure::Invalid {
            format,
            command: Some(command_name),
            message: message.to_owned(),
        }),
    }
}

fn decode_args<T: FromArgMatches>(matches: &ArgMatches) -> Result<T, &'static str> {
    T::from_arg_matches(matches).map_err(|error| safe_parse_message(error.kind()))
}

fn parse_command(root: &ArgMatches, leaf: &ArgMatches) -> Result<Command, &'static str> {
    Ok(match root.subcommand() {
        Some(("project", project))
            if project
                .subcommand_name()
                .is_some_and(ProjectWrite::has_subcommand) =>
        {
            Command::ProjectWrite(decode_args(project)?)
        }
        Some(("project", project)) => Command::ProjectRead(decode_args(project)?),
        Some(("conversation", conversation)) if conversation.subcommand_name() == Some("list") => {
            Command::ConversationList(decode_args(leaf)?)
        }
        Some(("conversation", conversation))
            if conversation.subcommand_name() == Some("import") =>
        {
            Command::ConversationImport(decode_args(leaf)?)
        }
        Some(("artifact", artifact)) => Command::DoltArtifact(artifact::decode(artifact, leaf)?),
        Some(("bot", bot)) if bot.subcommand_name() == Some("register") => {
            Command::Bot(BotCommand::Register(decode_args(leaf)?))
        }
        Some(("bot", bot)) if bot.subcommand_name() == Some("retire") => {
            Command::Bot(BotCommand::Retire(decode_args(leaf)?))
        }
        Some(("issue", issue)) => issue::parse(root, issue, leaf)?,
        Some(("resource", resource)) => Command::Resource(decode_args(resource)?),
        Some(("workspace", workspace)) => Command::Workspace(decode_args(workspace)?),
        Some(("backup", backup)) => Command::Backup(decode_args(backup)?),
        Some(("operation", operation)) => Command::Operation(decode_args(operation)?),
        Some(("label", label)) => Command::Label(decode_args(label)?),
        _ => decode_args::<Cli>(root)?.command,
    })
}

fn invalid_parse(
    cli: &mut clap::Command,
    matches: Option<&ArgMatches>,
    command: Option<String>,
    format: Format,
    kind: ErrorKind,
) -> ParseFailure {
    let message = safe_parse_message(kind);
    let message = if format == Format::Text {
        cli.build();
        format!("{message}\n\n{}", usage_for(cli, matches))
    } else {
        message.to_owned()
    };
    ParseFailure::Invalid {
        format,
        command,
        message,
    }
}

fn defer_project_check(command: clap::Command) -> clap::Command {
    command.mut_arg("project", |arg| {
        arg.value_parser(StringValueParser::new().map(ProjectId::Ordinary))
    })
}

fn add_leaf_options(command: clap::Command) -> clap::Command {
    if command.get_name() == "context" && command.has_subcommands() {
        CommonArgs::augment_args(command.mut_subcommands(add_leaf_options))
    } else if command.has_subcommands() {
        command.mut_subcommands(add_leaf_options)
    } else {
        CommonArgs::augment_args(command)
    }
}

fn matched_leaf<'a>(
    cli: &clap::Command,
    matches: &'a ArgMatches,
) -> Option<(String, &'a ArgMatches)> {
    let (first, subcommand) = matches.subcommand()?;
    // Only registered names may reach response and diagnostic command fields.
    let domain = cli.find_subcommand(first)?;
    let first = domain.get_name();
    if let Some((second, leaf)) = subcommand.subcommand() {
        let second = domain.find_subcommand(second)?.get_name();
        Some((format!("{first} {second}"), leaf))
    } else if first == "context" || !domain.has_subcommands() {
        // A partial parse can stop in a domain before selecting a leaf.
        Some((first.to_owned(), subcommand))
    } else {
        None
    }
}

fn usage_for(cli: &mut clap::Command, matches: Option<&ArgMatches>) -> clap::builder::StyledStr {
    if let Some((name, args)) = matches.and_then(ArgMatches::subcommand) {
        let command = cli
            .find_subcommand_mut(name)
            .expect("matched CLI subcommand");
        return usage_for(command, Some(args));
    }
    cli.render_usage()
}

fn requested_format(root: Option<&ArgMatches>, leaf: Option<&ArgMatches>) -> Format {
    let requested_json = |args: &ArgMatches| {
        args.try_get_one::<bool>("json").ok().flatten() == Some(&true)
            || args
                .try_get_occurrences::<OsString>("json")
                .ok()
                .flatten()
                .is_some_and(|mut occurrences| {
                    occurrences.any(|mut values| values.next().is_none())
                })
            || args
                .try_get_many::<Format>("format")
                .ok()
                .flatten()
                .is_some_and(|mut values| values.any(|value| *value == Format::Json))
    };
    if root.into_iter().chain(leaf).any(requested_json)
        || (context_resolve_parent(root).is_some_and(requested_json))
    {
        Format::Json
    } else {
        Format::Text
    }
}

// These options are still forbidden here. Read them for the JSON error envelope.
fn context_resolve_parent(root: Option<&ArgMatches>) -> Option<&ArgMatches> {
    let ("context", parent) = root?.subcommand()? else {
        return None;
    };
    matches!(parent.subcommand(), Some(("resolve", _))).then_some(parent)
}

fn safe_parse_message(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand => {
            "An argument or command is not recognized."
        }
        ErrorKind::MissingRequiredArgument
        | ErrorKind::MissingSubcommand
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            "A required argument or command is missing."
        }
        ErrorKind::ArgumentConflict => "Arguments conflict.",
        _ => "An argument has a missing or invalid value.",
    }
}

impl CommonArgs {
    fn resolve(self, leaf: Self) -> Result<CommonOptions, &'static str> {
        let CommonArgs {
            workspace,
            work_root,
            project,
            format,
            json,
        } = self;
        let format = one_value(format, leaf.format, "Conflicting --format values.")?;
        let format = match (json || leaf.json, format) {
            (true, Some(Format::Text)) => return Err("--json conflicts with --format text."),
            (true, _) => Some(Format::Json),
            (false, format) => format,
        };
        Ok(CommonOptions {
            workspace: one_path(workspace, leaf.workspace, "Conflicting --workspace values.")?,
            work_root: one_path(work_root, leaf.work_root, "Conflicting --work-root values.")?,
            project: one_value(project, leaf.project, "Conflicting --project values.")?,
            format,
        })
    }
}

fn one_value<T: Eq>(
    root: impl IntoIterator<Item = T>,
    leaf: impl IntoIterator<Item = T>,
    conflict: &'static str,
) -> Result<Option<T>, &'static str> {
    let mut values = root.into_iter().chain(leaf);
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.any(|value| value != first) {
        Err(conflict)
    } else {
        Ok(Some(first))
    }
}

fn one_path(
    root: Vec<PathBuf>,
    leaf: Vec<PathBuf>,
    conflict: &'static str,
) -> Result<Option<PathBuf>, &'static str> {
    // Compare the supplied spellings without normalizing path syntax.
    one_value(
        root.into_iter().map(PathBuf::into_os_string),
        leaf.into_iter().map(PathBuf::into_os_string),
        conflict,
    )
    .map(|value: Option<OsString>| value.map(PathBuf::from))
}

impl Command {
    // Preserve the custom parsers' selection errors ahead of malformed role
    // options. Other commands validate after the role and review are assigned.
    fn validate_before_role(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            Self::ConversationImport(args) => args.validate(common),
            Self::ConversationList(_) if common.project.is_some() => {
                Err("Conversation list accepts only explicit workspace and Queen selection.")
            }
            Self::DoltArtifact(_) if common.project.is_some() => {
                Err("Use Artifact --scope or --area instead of --project.")
            }
            Self::ProjectRead(_) if common.project.is_some() => {
                Err("Dolt Project reads accept only an explicit local database and workspace ID.")
            }
            Self::ProjectWrite(_) if common.project.is_some() => Err(
                "Project mutations require an explicit current workspace and positional record IDs.",
            ),
            _ => Ok(()),
        }
    }

    fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.work_root.is_some()
            && !matches!(
                self,
                Self::Config(_)
                    | Self::Workspace(WorkspaceAction::Readiness(_))
                    | Self::Draft(_)
                    | Self::Issue(_)
                    | Self::IssueCreate(_)
                    | Self::IssueUpdate(_)
                    | Self::IssueNote(_)
                    | Self::IssueTransition(_)
                    | Self::Area(_)
                    | Self::IssueDependency(_, _)
                    | Self::IssueParent(_)
                    | Self::Resource(_)
                    | Self::Label(_)
                    | Self::Directive(_)
                    | Self::Bot(_)
                    | Self::Conversation(_)
                    | Self::ConversationList(_)
                    | Self::ConversationImport(_)
                    | Self::DoltArtifact(_)
                    | Self::ProjectRead(_)
                    | Self::ProjectWrite(_)
                    | Self::Validate(_)
                    | Self::Context(ContextCommand::Resolve(_))
                    | Self::Operation(OperationCommand::Show(_))
            )
        {
            return Err("This command does not accept --work-root.");
        }
        match self {
            #[cfg(target_os = "linux")]
            Self::Dev(_) if common.workspace.is_some() || common.project.is_some() => {
                Err("Development commands do not accept workspace or project overrides.")
            }
            Self::Config(command) => command.validate(common),
            Self::Validate(args) => args.validate_dolt_selection(common),
            Self::Operation(OperationCommand::Show(_)) => {
                if common.project.is_some() {
                    return Err("Operation show requires exact current Area and Issue scope.");
                }
                Ok(())
            }
            Self::Context(ContextCommand::Resolve(args)) => args.validate(common),
            Self::Area(command) => command.validate_dolt_selection(common),
            Self::Resource(command) => command.validate_dolt_selection(common),
            Self::Workspace(action) => action.validate(common),
            Self::Backup(command) => command.validate(common),
            Self::Issue(IssueCommand::Show(args)) => args.validate_dolt_selection(common),
            Self::IssueCreate(_) => {
                if common.project.is_some() {
                    return Err("Issue create requires exact current Area scope.");
                }
                Ok(())
            }
            Self::IssueUpdate(_) => {
                if common.project.is_some() {
                    return Err("Issue update requires exact current Area and Issue scope.");
                }
                Ok(())
            }
            Self::IssueTransition(_) => {
                if common.project.is_some() {
                    return Err("Issue transitions require exact current Area and Issue scope.");
                }
                Ok(())
            }
            Self::IssueDependency(_, _) => {
                if common.project.is_some() {
                    return Err(
                        "Issue dependency edits require exact current Issue and Area scopes.",
                    );
                }
                Ok(())
            }
            Self::IssueParent(_) => {
                if common.project.is_some() {
                    return Err("Issue parent edits require exact current Issue and Area scopes.");
                }
                Ok(())
            }
            Self::IssueNote(args) => args.validate(common),
            Self::Conversation(command) => command.validate(common),
            Self::Bot(command) => command.validate(common),
            _ => Ok(()),
        }
    }
}
