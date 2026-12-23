mod conversation;
pub(crate) mod draft;
mod project;
mod review;
mod role;

use std::ffi::OsString;
use std::path::PathBuf;
use std::str::FromStr;

use clap::{
    Arg, ArgAction, ArgMatches, Args, CommandFactory, FromArgMatches, Parser, Subcommand,
    ValueEnum,
    builder::{OsStringValueParser, StringValueParser, TypedValueParser},
    error::{ContextKind, ContextValue, ErrorKind},
    parser::ValueSource,
    value_parser,
};

pub(crate) use conversation::{ConversationImportArgs, ConversationListArgs};
#[cfg(target_os = "linux")]
pub(crate) use project::ProjectAddIssueArgs;
pub(crate) use project::{ProjectRead, ProjectWrite};
#[cfg(target_os = "linux")]
pub(crate) use review::Decision as ReviewDecision;
pub(crate) use review::WriteReview;
pub(crate) use role::AgentRole;
#[cfg(target_os = "linux")]
pub(crate) use role::ProjectCaller;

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
    IssueSelect(IssueTransitionArgs),
    #[command(skip)]
    IssueClaim(IssueClaimArgs),
    #[command(skip)]
    IssueCancel(IssueReconcileArgs),
    #[command(skip)]
    IssueReopen(IssueReconcileArgs),
    #[command(skip)]
    IssueRelease(IssueReleaseArgs, bool),
    #[command(skip)]
    IssueSubmit(IssueSubmitArgs),
    #[command(skip)]
    IssueSubmitEpic(IssueSubmitEpicArgs),
    #[command(skip)]
    IssueRequestChanges(IssueReviewArgs),
    #[command(skip)]
    IssueAccept(IssueAcceptArgs),
    #[command(skip)]
    IssueDependency(IssueDependencyArgs, bool),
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

#[cfg(target_os = "linux")]
#[derive(Subcommand)]
pub(crate) enum DevCommand {
    /// Print the supported hive-dev protocol.
    Capability,
    /// Register a backup copy in hive-dev without importing conversations.
    Import {
        /// Completed backup create directory.
        #[arg(long)]
        source: PathBuf,
        /// Fresh workspace under XDG_DATA_HOME/hive-dev.
        #[arg(long)]
        target: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum OperationCommand {
    /// Inspect the durable outcome of one request.
    Show(OperationShowArgs),
}

#[derive(Args)]
pub(crate) struct OperationShowArgs {
    #[arg(value_name = "REQUEST_ID")]
    pub(crate) request_id: Option<String>,
    /// Inspect a planning receipt as the workspace operator or assigned Queen.
    #[arg(long, value_enum, conflicts_with_all = ["invocation_id", "evidence_file"])]
    pub(crate) planning: Option<PlanningOperation>,
    /// Exact destination of an inspected Project membership request.
    #[arg(long, requires = "planning")]
    pub(crate) target_project: Option<String>,
    /// Require the original request fingerprint in the planning receipt.
    #[arg(long, requires = "planning")]
    pub(crate) fingerprint: Option<String>,
    #[arg(long)]
    pub(crate) area: Option<String>,
    #[arg(long)]
    pub(crate) issue: Option<String>,
    #[arg(long)]
    pub(crate) actor: Option<String>,
    #[arg(long)]
    pub(crate) invocation_id: Option<String>,
    #[arg(long)]
    pub(crate) evidence_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum PlanningOperation {
    AreaCreate,
    ProjectCreate,
    ProjectAddIssue,
}

#[derive(Subcommand)]
pub(crate) enum ContextCommand {
    /// Resolve bounded current workspace context.
    Resolve(ContextResolveArgs),
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ContextRole {
    Queen,
    Overlord,
    Drone,
}

#[derive(Args, Default)]
pub(crate) struct ContextResolveArgs {
    /// Reviewed local Hive system checkout at the workspace's policy pin.
    #[arg(long, value_name = "PATH")]
    pub(crate) policy_root: Option<PathBuf>,
    /// Exact commit of the selected workspace asset tree.
    #[arg(long, value_name = "OID")]
    pub(crate) asset_commit: Option<String>,
    /// Exact workflow participant reference.
    #[arg(long, value_name = "REF")]
    pub(crate) actor: Option<String>,
    /// Role policy to load. A registered Bot implies Queen.
    #[arg(long, value_enum)]
    pub(crate) role: Option<ContextRole>,
    #[arg(long, value_name = "UUID")]
    pub(crate) bot: Option<String>,
    #[arg(long, value_name = "UUID")]
    pub(crate) area: Option<String>,
    #[arg(long, value_name = "UUID-OR-#NUMBER")]
    pub(crate) issue: Option<String>,
    /// Inspect current Issue handoff references without resolving bodies.
    #[arg(long)]
    pub(crate) list_handoffs: bool,
    /// Exact UUIDv7 of an Artifact body to include. Repeat up to 25 times.
    #[arg(long, value_name = "UUID")]
    pub(crate) include_artifact: Vec<String>,
    /// Bounded versioned nonsecret JSON provenance for this request.
    #[arg(long, value_name = "PATH")]
    pub(crate) evidence_file: Option<PathBuf>,
    /// Independent invocation UUID required for current body declarations.
    #[arg(long, value_name = "UUID")]
    pub(crate) invocation_id: Option<String>,
    /// Continue one reference list using its previous next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    /// Total inline body budget in UTF-8 bytes.
    #[arg(long, value_name = "BYTES", allow_negative_numbers = true)]
    pub(crate) budget: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

pub(crate) const MAX_CONTEXT_ARTIFACTS: usize = 25;

#[derive(Subcommand)]
#[allow(
    dead_code,
    reason = "Configuration operations follow the CLI bootstrap"
)]
pub(crate) enum ConfigCommand {
    /// Show configuration and its provenance.
    Show(ConfigShowArgs),
    /// Validate and save the first scope for a work root.
    ///
    /// Start the registered workspace first. Find existing IDs with area list
    /// and project list. For an empty workspace, review area create and project
    /// create separately with --preview. Setup never replaces a saved selection.
    /// Verify it with config show --scope work-root --verify-runtime.
    /// See docs/guides/getting-started.md#first-ready-issue.
    Setup(ConfigSetupArgs),
    /// Export the current verified work-root selection to a new file.
    Export(ConfigExportArgs),
}

#[derive(Args)]
pub(crate) struct ConfigExportArgs {
    #[arg(long, value_name = "PATH")]
    pub(crate) destination: PathBuf,
}

#[derive(Args)]
#[allow(
    dead_code,
    reason = "Configuration operations follow the CLI bootstrap"
)]
pub(crate) struct ConfigScopeArgs {
    #[arg(long, value_enum, default_value = "resolved")]
    pub(crate) scope: ConfigScope,
}

#[derive(Args)]
pub(crate) struct ConfigShowArgs {
    #[command(flatten)]
    pub(crate) target: ConfigScopeArgs,
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[arg(long)]
    pub(crate) resource: Option<PathBuf>,
    /// Verify and show the current owned endpoint for work-root settings.
    #[arg(long)]
    pub(crate) verify_runtime: bool,
    #[command(flatten)]
    pub(crate) dolt_target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ConfigSetupArgs {
    /// Select an exact Area UUIDv7 or root-relative slug path.
    #[arg(long, value_name = "UUID-OR-SLUG-PATH")]
    pub(crate) area: Option<String>,
    /// Select an active workspace from the local scope bindings.
    #[arg(long, conflicts_with_all = ["workspace", "from_file"])]
    pub(crate) workspace_slug: Option<String>,
    /// Apply a pathless selection using the local binding for its workspace UUID.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["workspace", "area", "project"])]
    pub(crate) from_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) dolt_target: DoltTargetArgs,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ConfigScope {
    Workspace,
    Resolved,
    WorkRoot,
}

#[derive(Args)]
pub(crate) struct ListArgs {
    #[arg(long, default_value_t = 25, value_parser = value_parser!(u32).range(1..=500))]
    pub(crate) limit: u32,
}

pub(crate) enum DoltArtifactCommand {
    List(ArtifactListArgs),
    Show(ArtifactShowArgs),
    Create(ArtifactCreateArgs),
    Update(ArtifactUpdateArgs),
}

#[derive(Args)]
pub(crate) struct ArtifactCreateArgs {
    /// An exact Area UUIDv7 for a direct link. Omit for a standalone Artifact.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Expected revision of the selected Area as AREA=REV.
    #[arg(long)]
    pub(crate) if_match: Option<String>,
    #[arg(long)]
    pub(crate) kind: String,
    #[arg(long)]
    pub(crate) title: String,
    /// UTF-8 Markdown file, up to 64 KiB.
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    /// Current direct-Area delegation. Requires its saved --evidence-file reference.
    #[arg(long, requires = "evidence_file", conflicts_with_all = ["preview", "decision"])]
    pub(crate) delegation_source: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ArtifactUpdateArgs {
    /// Exact Artifact UUIDv7.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    /// The Artifact's single direct Area link. Omit for a standalone Artifact.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Expected Artifact revision as ARTIFACT=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    /// Replacement UTF-8 Markdown file, up to 64 KiB.
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ArtifactListArgs {
    /// Select one direct scope as area:UUID, project:UUID, issue:UUID, or resource:UUID.
    #[arg(long, value_name = "KIND:ID", allow_negative_numbers = true)]
    pub(crate) scope: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ArtifactShowArgs {
    /// Exact Artifact UUIDv7.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) id: String,
    /// Cover a direct link as KIND:ID. Repeat for every linked scope.
    #[arg(long, value_name = "KIND:ID", allow_negative_numbers = true)]
    pub(crate) scope: Vec<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum DirectiveCommand {
    /// List directives in the selected scope.
    List {
        #[arg(long, value_enum, default_value = "active")]
        status: DirectiveStatus,
        #[command(flatten)]
        page: ListArgs,
        #[arg(long)]
        cursor: Option<String>,
        #[command(flatten)]
        selection: DirectiveSelection,
    },
    /// Read a directive in the selected scope.
    Show {
        #[arg(value_parser = parse_slug)]
        id: String,
        #[command(flatten)]
        selection: DirectiveSelection,
    },
}

#[derive(Args)]
pub(crate) struct DirectiveSelection {
    #[arg(long)]
    pub(crate) workspace_scope: bool,
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Clone, Debug, ValueEnum)]
pub(crate) enum DirectiveStatus {
    Proposed,
    Active,
    Superseded,
    Withdrawn,
    All,
}

#[derive(Subcommand)]
pub(crate) enum BotCommand {
    /// Register a Queen from a reviewed, committed Soul.
    #[command(skip)]
    Register(BotRegisterArgs),
    /// Retire an execution-reconciled Queen.
    #[command(skip)]
    Retire(BotRetireArgs),
    /// List registered Queens.
    List {
        #[command(flatten)]
        page: ListArgs,
        /// Registry filter (active by default, retired, or all).
        #[arg(long)]
        status: Option<String>,
        /// Continue from next_cursor.
        #[arg(long)]
        cursor: Option<String>,
        #[command(flatten)]
        target: DoltTargetArgs,
    },
    /// Show a registered Bot's identity and routing metadata.
    Show {
        #[arg(value_name = "BOT-ID", value_parser = parse_slug)]
        bot_id: String,
        /// Inspect the Soul at this full asset Git commit.
        #[arg(long)]
        asset_commit: Option<String>,
        #[command(flatten)]
        target: DoltTargetArgs,
    },
}

#[derive(Args)]
pub(crate) struct BotRegisterArgs {
    /// Canonical lowercase kebab-case registry slug.
    #[arg(long)]
    pub(crate) slug: String,
    #[arg(long)]
    pub(crate) name: String,
    /// Exact lowercase Git commit object ID of the clean asset HEAD.
    #[arg(long, value_name = "REV")]
    pub(crate) asset_revision: String,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Current request-bound operator decision.
    #[arg(long)]
    pub(crate) evidence_file: PathBuf,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct BotRetireArgs {
    /// Exact lowercase Queen UUIDv7.
    pub(crate) bot_id: String,
    /// Expected active Queen revision.
    #[arg(long)]
    pub(crate) if_match: String,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Current request-bound review of the execution reconciliation.
    #[arg(long)]
    pub(crate) evidence_file: PathBuf,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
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

#[derive(Args)]
pub(crate) struct ReadinessArgs {
    /// Expected owning Area UUIDv7 in the saved work-root scope.
    #[arg(long, value_name = "UUID")]
    pub(crate) area: String,
    /// Exact Issue UUIDv7 to check for readiness and Project membership.
    #[arg(long, value_name = "UUID")]
    pub(crate) issue: String,
    /// Reviewed system checkout at the workspace policy pin.
    #[arg(long, value_name = "PATH")]
    pub(crate) policy_root: PathBuf,
    /// Reviewed commit of the workspace asset tree.
    #[arg(long, value_name = "OID")]
    pub(crate) asset_commit: String,
    /// Host-approved workflow participant for reference discovery.
    #[arg(long, value_name = "REF")]
    pub(crate) actor: String,
    #[arg(long, value_enum)]
    pub(crate) role: ContextRole,
    /// Registered Queen, when applicable.
    #[arg(long, value_name = "UUID")]
    pub(crate) bot: Option<String>,
    /// Current Context evidence for Directive receipts only.
    #[arg(long, value_name = "PATH")]
    pub(crate) evidence_file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum WorkspaceAction {
    /// Initialize a new workspace in an existing empty directory.
    Init {
        #[arg(long, value_name = "EMPTY_DIR")]
        target: PathBuf,
        /// Register this new workspace for the local runtime.
        #[arg(long)]
        register_runtime: bool,
    },
    /// Check an empty init target or inspect an explicit workspace without changes.
    Doctor {
        /// Existing empty directory to check before initialization.
        #[arg(long, value_name = "EMPTY_DIR")]
        target: Option<PathBuf>,
        #[command(flatten)]
        endpoint: DoltTargetArgs,
    },
    /// Check local prerequisites for one Issue without starting work.
    ///
    /// Run inside --work-root. Supply --workspace, --workspace-id and --project
    /// to confirm the saved selection. A pass covers only this observation.
    Readiness(ReadinessArgs),
    #[command(flatten)]
    Runtime(WorkspaceCommand),
}

#[derive(Subcommand)]
pub(crate) enum BackupCommand {
    /// Create a local backup of a stopped, registered workspace.
    Create {
        #[arg(long, value_name = "NEW_DIR")]
        destination: PathBuf,
        /// Include verified private Queen conversation snapshots.
        #[arg(long)]
        include_conversations: bool,
    },
    /// Restore a local backup into a separate inactive workspace.
    Restore {
        #[arg(long, value_name = "SNAPSHOT")]
        source: PathBuf,
        #[arg(long, value_name = "EMPTY_DIR")]
        target: PathBuf,
        /// Restore the private Queen conversations listed in the backup.
        #[arg(long)]
        include_conversations: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum WorkspaceCommand {
    /// Observe the selected workspace and local runtime evidence.
    Status(DoltTargetArgs),
    /// Start Dolt for an explicitly selected active workspace.
    Start {
        #[arg(long, value_name = "PATH")]
        dolt_bin: std::path::PathBuf,
        #[arg(long, value_name = "PORT")]
        port: OsString,
    },
    /// Gracefully stop the owned Dolt process for an explicitly selected workspace.
    Stop,
    /// Upgrade a stopped workspace to support shared Project slugs.
    MigrateProjectSlugs,
    /// Resolve one pending request after a verified workspace stop.
    Recover {
        #[arg(long, value_name = "PATH")]
        dolt_bin: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum ConversationCommand {
    /// Show one preserved Queen conversation.
    Show(ConversationSelectionArgs),
    /// Export one preserved Queen conversation to a new Markdown file.
    Export {
        #[command(flatten)]
        selection: ConversationSelectionArgs,
        /// Explicit path to a new Markdown file.
        #[arg(long, value_name = "PATH")]
        destination: Option<PathBuf>,
    },
}

#[derive(Args)]
pub(crate) struct ConversationSelectionArgs {
    /// Canonical lowercase UUIDv7 of the registered Queen.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) bot: Option<OsString>,
    /// Canonical lowercase UUIDv7 of the preserved conversation.
    #[arg(long, value_name = "UUID", allow_negative_numbers = true)]
    pub(crate) id: Option<OsString>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum AreaCommand {
    /// List committed root Areas or the direct children of one Area.
    List(AreaListArgs),
    /// Show the committed Area hierarchy or one subtree.
    Tree(AreaTreeArgs),
    /// Show one committed Area.
    Show(AreaShowArgs),
    /// Create a root Area or a direct child of an explicit parent.
    Create(AreaCreateArgs),
}

#[derive(Args)]
pub(crate) struct AreaCreateArgs {
    #[arg(long)]
    pub(crate) slug: String,
    #[arg(long)]
    pub(crate) name: String,
    /// Exact parent UUIDv7. Omit for a root Area.
    #[arg(long)]
    pub(crate) parent: Option<String>,
    /// Expected revision of the selected parent as PARENT=REV.
    #[arg(long)]
    pub(crate) if_match: Option<String>,
    #[arg(long)]
    pub(crate) actor: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Create directly (the default for an assigned Queen).
    #[arg(long, conflicts_with_all = ["evidence_file", "preview", "inline_decision"])]
    pub(crate) direct: bool,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct AreaListArgs {
    /// Select the direct children of this canonical lowercase UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) parent: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct AreaTreeArgs {
    /// Select the subtree rooted at this canonical lowercase UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) root: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct AreaShowArgs {
    /// Canonical lowercase UUIDv7 Area selector.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum ResourceCommand {
    /// List committed Resource metadata in one explicit scope.
    List(ResourceListArgs),
    /// Show one committed Resource and its stored URI.
    Show(ResourceShowArgs),
}

#[derive(Args)]
pub(crate) struct ResourceListArgs {
    /// Select Resources across the workspace.
    #[arg(long)]
    pub(crate) all: bool,
    /// Select Resources directly linked to this Area UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    /// Select Resources directly linked to this Issue UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) issue: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ResourceShowArgs {
    /// Canonical lowercase UUIDv7 Resource selector.
    #[arg(value_name = "ID", allow_negative_numbers = true)]
    pub(crate) resource: String,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum LabelCommand {
    /// List committed Labels in one explicit scope.
    List(LabelListArgs),
}

#[derive(Args)]
pub(crate) struct LabelListArgs {
    /// Select all workspace Labels, including unlinked Labels.
    #[arg(long)]
    pub(crate) all: bool,
    /// Select Labels on Issues owned directly by this Area UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    /// Select Labels linked directly to this Issue UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) issue: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Subcommand)]
pub(crate) enum IssueCommand {
    /// Show an Issue and its bounded direct relation IDs.
    Show(IssueShowArgs),
    /// List committed Issue summaries.
    List(IssueListArgs),
    /// List committed executable todo Issues that are ready.
    ///
    /// The configured default requires both the owning Area and direct Project
    /// membership. Check issue list for backlog and issue blocked for reasons.
    /// After project add-issue, use the new Issue revision for issue select.
    /// See docs/guides/getting-started.md#first-ready-issue.
    Ready(IssueListArgs),
    /// List committed executable todo Issues with readiness blockers.
    Blocked(IssueListArgs),
}

#[derive(Args)]
pub(crate) struct IssueNoteArgs {
    /// Exact Issue UUIDv7.
    pub(crate) issue: String,
    /// Choose progress, evidence or handoff.
    #[arg(long)]
    pub(crate) kind: String,
    /// Exact Area UUIDv7.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Exact active Claim UUIDv7.
    #[arg(long)]
    pub(crate) claim: String,
    /// Actor reference of the Claim holder.
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected Issue revision as ISSUE=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    #[arg(long)]
    pub(crate) request_id: String,
    /// UTF-8 Issue note file.
    #[arg(long)]
    pub(crate) file: PathBuf,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueCreateArgs {
    /// Exact Area UUIDv7.
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Issue type.
    #[arg(long = "type", value_name = "TYPE", value_parser = ["epic", "feature", "task", "bug"])]
    pub(crate) kind: String,
    /// Title of the backlog Issue.
    #[arg(long)]
    pub(crate) title: String,
    /// Operator-selected actor reference.
    #[arg(long)]
    pub(crate) actor: String,
    /// Exact request UUID.
    #[arg(long)]
    pub(crate) request_id: String,
    /// Optional UTF-8 Issue body file.
    #[arg(long)]
    pub(crate) file: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueUpdateArgs {
    /// Exact Issue UUIDv7.
    pub(crate) issue: String,
    /// Exact owning Area UUIDv7.
    #[arg(long)]
    pub(crate) area: Option<String>,
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Replacement UTF-8 Issue body file.
    #[arg(long)]
    pub(crate) file: Option<PathBuf>,
    /// Replacement UTF-8 acceptance criteria file.
    #[arg(long)]
    pub(crate) acceptance_file: Option<PathBuf>,
    /// Priority (0–3).
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=3))]
    pub(crate) priority: Option<u8>,
    /// Set a hold reason.
    #[arg(long, conflicts_with = "clear_hold")]
    pub(crate) hold: Option<String>,
    /// Remove the current hold.
    #[arg(long)]
    pub(crate) clear_hold: bool,
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected Issue revision as ISSUE=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueTransitionArgs {
    /// Exact Issue UUIDv7.
    pub(crate) issue: String,
    /// Exact owning Area UUIDv7 (defaults to the selected workspace’s work-root Area).
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Operator-selected actor reference.
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected Issue revision as ISSUE=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    /// Exact request UUID.
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueDependencyArgs {
    /// Exact dependent Issue UUIDv7.
    pub(crate) issue: String,
    /// Exact prerequisite Issue UUIDv7.
    pub(crate) prerequisite: String,
    /// Exact owning Area UUIDv7 of the dependent Issue.
    #[arg(long)]
    pub(crate) area: String,
    /// Exact owning Area UUIDv7 of the prerequisite Issue.
    #[arg(long)]
    pub(crate) prerequisite_area: String,
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected revision as ISSUE=REV, once per endpoint.
    #[arg(long, num_args = 1, required = true)]
    pub(crate) if_match: Vec<String>,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Fresh, request-bound decision file covering both endpoints.
    #[arg(long, required = true)]
    pub(crate) evidence_file: Option<PathBuf>,
    #[arg(skip)]
    pub(crate) role: Option<AgentRole>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueParentArgs {
    /// Exact child Issue UUIDv7.
    pub(crate) issue: String,
    /// Exact owning Area UUIDv7 of the child.
    #[arg(long)]
    pub(crate) area: String,
    /// Exact current parent UUIDv7. Omit when attaching a parentless Issue.
    #[arg(long, requires = "old_parent_area")]
    pub(crate) old_parent: Option<String>,
    #[arg(long, requires = "old_parent")]
    pub(crate) old_parent_area: Option<String>,
    /// Exact new parent UUIDv7.
    #[arg(
        long,
        required_unless_present = "clear",
        conflicts_with = "clear",
        requires = "parent_area"
    )]
    pub(crate) parent: Option<String>,
    #[arg(long, requires = "parent")]
    pub(crate) parent_area: Option<String>,
    /// Remove the exact current parent.
    #[arg(long, requires = "old_parent")]
    pub(crate) clear: bool,
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected revision as ISSUE=REV, once per incident Issue.
    #[arg(long, num_args = 1, required = true)]
    pub(crate) if_match: Vec<String>,
    #[arg(long)]
    pub(crate) request_id: String,
    /// Fresh, request-bound decision file covering every endpoint.
    #[arg(long, required = true)]
    pub(crate) evidence_file: Option<PathBuf>,
    #[arg(skip)]
    pub(crate) role: Option<AgentRole>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueClaimArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Exact execution holder reference.
    #[arg(long)]
    pub(crate) holder: String,
}

#[derive(Args)]
pub(crate) struct IssueReconcileArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Reviewed reason for the lifecycle change.
    #[arg(long)]
    pub(crate) reason: String,
}

#[derive(Args)]
pub(crate) struct IssueStopArgs {
    #[command(flatten)]
    pub(crate) claim_args: IssueClaimArgs,
    /// Exact current Claim UUIDv7.
    #[arg(long)]
    pub(crate) claim: String,
    /// Reference selecting the stop attestation.
    #[arg(long)]
    pub(crate) stop_evidence: String,
    /// Source establishing the exact execution stopped (release or submit).
    #[arg(long, conflicts_with = "evidence_file", requires = "stopped_at")]
    pub(crate) stop_source_ref: Option<String>,
    /// Actual RFC 3339 stop observation (release or submit).
    #[arg(long, conflicts_with = "evidence_file", requires = "stop_source_ref")]
    pub(crate) stopped_at: Option<String>,
}

#[derive(Args)]
pub(crate) struct IssueReleaseArgs {
    #[command(flatten)]
    pub(crate) stopped: IssueStopArgs,
    /// Reason for ending execution responsibility.
    #[arg(long)]
    pub(crate) reason: String,
}

#[derive(Args)]
pub(crate) struct IssueSubmitArgs {
    #[command(flatten)]
    pub(crate) stopped: IssueStopArgs,
    /// Reference to the submitted result evidence.
    #[arg(long)]
    pub(crate) evidence: String,
    /// UTF-8 Markdown submission.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Args)]
pub(crate) struct IssueSubmitEpicArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Reference to the submitted result evidence.
    #[arg(long)]
    pub(crate) evidence: String,
    /// UTF-8 Markdown submission.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Args)]
pub(crate) struct IssueReviewArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Exact current submission transition UUIDv7.
    #[arg(long)]
    pub(crate) submission: String,
    /// Reference for this independent review or the authorization in the decision file.
    #[arg(long)]
    pub(crate) approval: String,
    /// UTF-8 Markdown review outcome.
    #[arg(long)]
    pub(crate) file: PathBuf,
    /// Independent reviewer of this submission. Must match actor and issuer.
    #[arg(long, conflicts_with = "evidence_file", requires = "reviewed_at")]
    pub(crate) reviewer_ref: Option<String>,
    /// Actual RFC 3339 time of the independent review.
    #[arg(long, conflicts_with = "evidence_file", requires = "reviewer_ref")]
    pub(crate) reviewed_at: Option<String>,
}

#[derive(Args)]
pub(crate) struct IssueAcceptArgs {
    #[command(flatten)]
    pub(crate) review: IssueReviewArgs,
    /// Exact cancelled immediate child acknowledged in this scope change. Repeat for each.
    #[arg(long)]
    pub(crate) ack_cancelled_child: Vec<String>,
}

#[derive(Args)]
pub(crate) struct IssueListArgs {
    /// Select Issues across the workspace.
    #[arg(long)]
    pub(crate) all: bool,
    /// Use an explicit Project without inheriting an Area from the work root.
    #[arg(long, conflicts_with_all = ["all", "area"])]
    pub(crate) project_only: bool,
    /// Select one exact Area UUIDv7.
    #[arg(long, value_name = "ID", allow_negative_numbers = true)]
    pub(crate) area: Option<String>,
    /// Filter by exact Issue status.
    #[arg(long)]
    pub(crate) status: Option<String>,
    /// Filter by exact Issue type.
    #[arg(long = "type", value_name = "TYPE")]
    pub(crate) kind: Option<String>,
    /// Filter by priority (0–3).
    #[arg(long, allow_negative_numbers = true)]
    pub(crate) priority: Option<String>,
    /// Filter by exact Label name.
    #[arg(long)]
    pub(crate) label: Option<String>,
    /// Page size (default 25, maximum 100).
    #[arg(long, default_value = "25", allow_negative_numbers = true)]
    pub(crate) limit: String,
    /// Continue from the previous page's next_cursor.
    #[arg(long)]
    pub(crate) cursor: Option<String>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueShowArgs {
    /// Canonical lowercase UUIDv7 or quoted #number Issue selector.
    #[arg(value_name = "ISSUE", allow_negative_numbers = true)]
    pub(crate) issue: String,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct ValidateArgs {
    /// Validate the whole workspace.
    #[arg(long)]
    pub(crate) all: bool,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

fn command_tree() -> clap::Command {
    let cli = role::root_options(CommonArgs::augment_args(
        Cli::command().mut_subcommands(add_leaf_options),
    ));
    let cli = issue_commands(cli);
    let cli = bot_commands(cli);
    let cli = project::add_commands(cli);
    let cli = conversation::add_commands(cli);
    let cli = cli.subcommand(
        clap::Command::new("artifact")
            .about("Inspect and manage committed Artifacts.")
            .subcommand_required(true)
            .subcommand(CommonArgs::augment_args(ArtifactListArgs::augment_args(
                clap::Command::new("list").about("List committed Artifact metadata in one scope."),
            )))
            .subcommand(CommonArgs::augment_args(ArtifactShowArgs::augment_args(
                clap::Command::new("show")
                    .about("Read one committed Artifact with explicit scope coverage."),
            )))
            .subcommand(add_leaf_options(ArtifactCreateArgs::augment_args(
                clap::Command::new("create")
                    .about("Create a standalone or directly Area-linked Artifact."),
            )))
            .subcommand(add_leaf_options(ArtifactUpdateArgs::augment_args(
                clap::Command::new("update").about("Replace the Markdown body of one Artifact."),
            ))),
    );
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
fn issue_commands(cli: clap::Command) -> clap::Command {
    cli.mut_subcommand("issue", |issue| {
        issue
            .subcommand(add_leaf_options(IssueNoteArgs::augment_args(
                clap::Command::new("note")
                    .about("Append a scoped progress note, evidence note, or handoff."),
            )))
            .subcommand(add_leaf_options(IssueCreateArgs::augment_args(
                clap::Command::new("create").about("Create a backlog Issue under an exact Area."),
            )))
            .subcommand(add_leaf_options(IssueUpdateArgs::augment_args(
                clap::Command::new("update").about("Edit an Issue at an exact revision."),
            )))
            .subcommand(add_leaf_options(IssueTransitionArgs::augment_args(
                clap::Command::new("select").about("Select a backlog Issue for planning."),
            )))
            .subcommand(add_leaf_options(IssueClaimArgs::augment_args(
                clap::Command::new("claim").about("Record an exclusive Claim for a ready Issue."),
            )))
            .subcommand(add_leaf_options(IssueReconcileArgs::augment_args(
                clap::Command::new("cancel").about("Cancel an Issue after execution has stopped."),
            )))
            .subcommand(add_leaf_options(IssueReconcileArgs::augment_args(
                clap::Command::new("reopen").about("Return a reconciled terminal Issue to todo."),
            )))
            .subcommand(add_leaf_options(IssueReleaseArgs::augment_args(
                clap::Command::new("release").about("Release the exact stopped execution Claim."),
            )))
            .subcommand(add_leaf_options(IssueReleaseArgs::augment_args(
                clap::Command::new("recover")
                    .about("Recover the exact stopped Claim with a reviewed decision."),
            )))
            .subcommand(add_leaf_options(IssueSubmitArgs::augment_args(
                clap::Command::new("submit").about("Submit a stopped execution for review."),
            )))
            .subcommand(add_leaf_options(IssueSubmitEpicArgs::augment_args(
                clap::Command::new("submit-epic").about("Submit a resolved epic for review."),
            )))
            .subcommand(add_leaf_options(IssueReviewArgs::augment_args(
                clap::Command::new("request-changes")
                    .about("Return the exact reviewed submission to todo."),
            )))
            .subcommand(add_leaf_options(IssueAcceptArgs::augment_args(
                clap::Command::new("accept")
                    .about("Accept the exact reviewed submission and close the Issue."),
            )))
            .subcommand(add_leaf_options(IssueParentArgs::augment_args(
                clap::Command::new("set-parent")
                    .about("Attach, move or clear an exact Issue parent."),
            )))
            .subcommand(add_leaf_options(IssueDependencyArgs::augment_args(
                clap::Command::new("add-dependency").about("Add an exact Issue prerequisite."),
            )))
            .subcommand(add_leaf_options(IssueDependencyArgs::augment_args(
                clap::Command::new("remove-dependency")
                    .about("Remove an exact Issue prerequisite."),
            )))
    })
}
fn bot_commands(cli: clap::Command) -> clap::Command {
    cli.mut_subcommand("bot", |bot| {
        bot.subcommand(add_leaf_options(BotRegisterArgs::augment_args(
            clap::Command::new("register")
                .about("Register a Queen from a reviewed, committed Soul."),
        )))
        .subcommand(add_leaf_options(BotRetireArgs::augment_args(
            clap::Command::new("retire").about("Retire an execution-reconciled Queen."),
        )))
    })
}

pub(crate) fn parse() -> Result<Invocation, ParseFailure> {
    parse_args(std::env::args_os().collect())
}

pub(crate) fn parse_args(args: Vec<std::ffi::OsString>) -> Result<Invocation, ParseFailure> {
    // Global clap arguments propagate values across levels. Separate declarations
    // retain every occurrence at the root and at the selected leaf.
    let mut cli = role::configure(command_tree(), &args);
    if let Some(result) = parse_dolt_artifact(&cli, &args) {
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
            .then(|| retry_issue_query(&cli, &args))
            .flatten()
            .map(Ok)
            .or_else(|| retry_config_show(&cli, &args, &mut config_error_matches))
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
            // Only use output options recognized by Clap, including on retry.
            // Values and positionals that resemble switches stay literal.
            let area_matches = match error.kind() {
                ErrorKind::UnknownArgument | ErrorKind::ValueValidation => {
                    retry_area_read(&cli, &args)
                }
                _ => None,
            };
            let partial = config_error_matches
                .or(area_matches)
                .or_else(|| retry_write_failure(&cli, &args, error.kind(), "area", &["create"]))
                .or_else(|| retry_scoped_read_failure(&cli, &args, &error, "bot"))
                .or_else(|| retry_scoped_read_failure(&cli, &args, &error, "directive"))
                .or_else(|| retry_scoped_read_failure(&cli, &args, &error, "context"))
                .or_else(|| retry_conversation_failure(&cli, &args, error.kind(), "show"))
                .or_else(|| retry_conversation_failure(&cli, &args, error.kind(), "export"))
                .or_else(|| {
                    ["issue", "bot", "resource", "label", "operation"]
                        .into_iter()
                        .find_map(|domain| retry_domain_failure(&cli, &args, &error, domain))
                })
                .or_else(|| retry_workspace_conflict(&cli, &args, error.kind()))
                .or_else(|| {
                    let partial = cli
                        .clone()
                        .ignore_errors(true)
                        .try_get_matches_from(&args)
                        .ok()?;
                    recover_unknown_long(&cli, &args, &partial, &error, "workspace")
                        .or_else(|| recover_unknown_long(&cli, &args, &partial, &error, "area"))
                        .or_else(|| recover_unknown_long(&cli, &args, &partial, &error, "backup"))
                        .or_else(|| recover_context_resolve(&cli, &args, &partial, &error))
                        .or(Some(partial))
                });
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
    let parsed = || -> Result<_, &'static str> {
        if let Some(("context", context)) = matches.subcommand()
            && context.subcommand().is_some()
            && ["workspace", "project", "format", "json"]
                .into_iter()
                .any(|id| context.value_source(id) == Some(ValueSource::CommandLine))
        {
            return Err("Supply common options before context or after resolve.");
        }
        let root = CommonArgs::from_arg_matches(&matches)
            .map_err(|error| safe_parse_message(error.kind()))?;
        let leaf_options =
            CommonArgs::from_arg_matches(leaf).map_err(|error| safe_parse_message(error.kind()))?;
        let common = root.resolve(leaf_options)?;
        let mut command = match matches.subcommand() {
            Some(("bot", bot)) if bot.subcommand_name() == Some("register") => {
                Command::Bot(BotCommand::Register(
                    BotRegisterArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                ))
            }
            Some(("bot", bot)) if bot.subcommand_name() == Some("retire") => {
                Command::Bot(BotCommand::Retire(
                    BotRetireArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                ))
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("note") => {
                Command::IssueNote(
                    IssueNoteArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("create") => {
                Command::IssueCreate(
                    IssueCreateArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("update") => {
                Command::IssueUpdate(
                    IssueUpdateArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("select") => {
                Command::IssueSelect(
                    IssueTransitionArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("claim") => {
                Command::IssueClaim(
                    IssueClaimArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue))
                if matches!(issue.subcommand_name(), Some("cancel" | "reopen")) =>
            {
                let args = IssueReconcileArgs::from_arg_matches(leaf)
                    .map_err(|error| safe_parse_message(error.kind()))?;
                if issue.subcommand_name() == Some("cancel") {
                    Command::IssueCancel(args)
                } else {
                    Command::IssueReopen(args)
                }
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("set-parent") => {
                Command::IssueParent(
                    IssueParentArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue))
                if matches!(issue.subcommand_name(), Some("release" | "recover")) =>
            {
                Command::IssueRelease(
                    IssueReleaseArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                    issue.subcommand_name() == Some("recover"),
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("submit") => {
                Command::IssueSubmit(
                    IssueSubmitArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("submit-epic") => {
                Command::IssueSubmitEpic(
                    IssueSubmitEpicArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("request-changes") => {
                Command::IssueRequestChanges(
                    IssueReviewArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue)) if issue.subcommand_name() == Some("accept") => {
                Command::IssueAccept(
                    IssueAcceptArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                )
            }
            Some(("issue", issue))
                if matches!(
                    issue.subcommand_name(),
                    Some("add-dependency" | "remove-dependency")
                ) =>
            {
                Command::IssueDependency(
                    IssueDependencyArgs::from_arg_matches(leaf)
                        .map_err(|error| safe_parse_message(error.kind()))?,
                    issue.subcommand_name() == Some("add-dependency"),
                )
            }
            Some(("resource", resource)) => Command::Resource(
                ResourceCommand::from_arg_matches(resource)
                    .map_err(|error| safe_parse_message(error.kind()))?,
            ),
            Some(("workspace", workspace)) => Command::Workspace(
                WorkspaceAction::from_arg_matches(workspace)
                    .map_err(|error| safe_parse_message(error.kind()))?,
            ),
            Some(("backup", backup)) => Command::Backup(
                BackupCommand::from_arg_matches(backup)
                    .map_err(|error| safe_parse_message(error.kind()))?,
            ),
            Some(("operation", operation)) => Command::Operation(
                OperationCommand::from_arg_matches(operation)
                    .map_err(|error| safe_parse_message(error.kind()))?,
            ),
            Some(("label", label)) => Command::Label(
                LabelCommand::from_arg_matches(label)
                    .map_err(|error| safe_parse_message(error.kind()))?,
            ),
            _ => {
                Cli::from_arg_matches(&matches)
                    .map_err(|error| safe_parse_message(error.kind()))?
                    .command
            }
        };
        let role = role::resolve(&matches)?;
        command.assign_role(role);
        if command.issue_transition_args().is_some_and(|args| {
            args.review.evidence_file.is_none() && args.review.routine_role().is_none()
        }) && review::inline_command(&matches).is_none()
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

fn retry_workspace_conflict(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
) -> Option<ArgMatches> {
    if kind != ErrorKind::ArgumentConflict {
        return None;
    }
    cli.find_subcommand("workspace")?;
    // Accept repeated selection options only to recover output flags.
    // Workspace commands take no positional values. A standalone -- ends options, while
    // attached values stay intact for Clap. Keep the original parse error.
    let end = args
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, arg)| *arg == "--")
        .map_or(args.len(), |(index, _)| index);
    cli.clone()
        .mut_subcommand("workspace", |workspace| {
            workspace.mut_subcommands(|leaf| {
                leaf.mut_args(|arg| match arg.get_id().as_str() {
                    "target" | "workspace_id" | "database" | "port" | "dolt_bin" => {
                        arg.action(ArgAction::Append)
                    }
                    _ => arg,
                })
            })
        })
        .try_get_matches_from(&args[..end])
        .ok()
}

fn parse_dolt_artifact(
    cli: &clap::Command,
    args: &[OsString],
) -> Option<Result<Invocation, ParseFailure>> {
    if !args.iter().any(|arg| arg == "artifact") {
        return None;
    }
    let strict = cli.clone();

    // Recover the output format after malformed options.
    // Only the strict parser can supply arguments to dispatch.
    let recover_value = |arg: clap::Arg| {
        arg.value_parser(OsStringValueParser::new())
            .action(ArgAction::Append)
            .allow_negative_numbers(true)
            .num_args(0..=1)
    };
    let recover_common = |command: clap::Command| {
        command.mut_args(|arg| match arg.get_id().as_str() {
            "project" | "workspace" => recover_value(arg),
            _ => arg,
        })
    };
    let probe = recover_common(strict.clone()).mut_subcommand("artifact", |artifact| {
        artifact.mut_subcommands(|leaf| {
            if matches!(leaf.get_name(), "create" | "update") {
                return write_error_options(leaf).mut_args(|arg| {
                    if arg.get_id() == "id" {
                        arg.num_args(0..=1)
                    } else {
                        arg
                    }
                });
            }
            if !matches!(leaf.get_name(), "list" | "show") {
                return leaf;
            }
            let list = leaf.get_name() == "list";
            let leaf = recover_common(leaf)
                .disable_help_flag(true)
                .arg(
                    clap::Arg::new("help")
                        .long("help")
                        .short('h')
                        .action(ArgAction::SetTrue),
                )
                .mut_args(|arg| match arg.get_id().as_str() {
                    "database" | "workspace_id" | "port" | "scope" | "limit" | "cursor"
                    | "work_root" => recover_value(arg),
                    "id" => arg
                        .value_parser(OsStringValueParser::new())
                        .required(false)
                        .num_args(0..),
                    _ => arg,
                });
            let leaf = ["kind", "file", "actor"]
                .into_iter()
                .fold(leaf, |leaf, name| {
                    leaf.arg(recover_value(clap::Arg::new(name).long(name)))
                });
            if list {
                leaf.arg(
                    clap::Arg::new("extra")
                        .value_parser(OsStringValueParser::new())
                        .num_args(0..),
                )
            } else {
                leaf
            }
        })
    });
    let (matched, recovery_error) = match probe.clone().try_get_matches_from(args) {
        Ok(matches) => (matches, None),
        Err(error) if error.kind() == ErrorKind::UnknownArgument => {
            let partial = probe
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            // Keep probe-only positionals from absorbing a detached value.
            let retry = probe.mut_subcommand("artifact", |artifact| {
                artifact
                    .mut_subcommand("list", |list| list.mut_arg("extra", |arg| arg.last(true)))
                    .mut_subcommand("show", |show| show.mut_arg("id", |arg| arg.num_args(0..=1)))
            });
            let matches = retry_write_failure(
                &strict,
                args,
                error.kind(),
                "artifact",
                &["create", "update"],
            )
            .or_else(|| recover_unknown_long(&retry, args, &partial, &error, "artifact"))
            .unwrap_or(partial);
            (matches, Some(error.kind()))
        }
        Err(_) => return None,
    };
    let (command_name, leaf) = matched_leaf(&strict, &matched)?;
    if !matches!(
        command_name.as_str(),
        "artifact list" | "artifact show" | "artifact create" | "artifact update"
    ) {
        return None;
    }
    let format = requested_format(Some(&matched), Some(leaf));
    let invalid = |message: &str| ParseFailure::Invalid {
        format,
        command: Some(command_name.clone()),
        message: message.to_owned(),
    };

    if let Some(error) = recovery_error {
        return Some(Err(invalid(safe_parse_message(error))));
    }

    Some((|| {
        let matches = strict.try_get_matches_from(args).map_err(|error| {
            if error.kind() == ErrorKind::DisplayHelp {
                ParseFailure::Display(error)
            } else {
                invalid(safe_parse_message(error.kind()))
            }
        })?;
        let (_, leaf) = matched_leaf(cli, &matches).expect("matched Dolt Artifact command");
        let common = CommonArgs::from_arg_matches(&matches)
            .and_then(|root| CommonArgs::from_arg_matches(leaf).map(|options| (root, options)))
            .map_err(|error| invalid(safe_parse_message(error.kind())))?;
        let common = common.0.resolve(common.1).map_err(invalid)?;
        let command = match command_name.as_str() {
            "artifact list" => {
                ArtifactListArgs::from_arg_matches(leaf).map(DoltArtifactCommand::List)
            }
            "artifact show" => {
                ArtifactShowArgs::from_arg_matches(leaf).map(DoltArtifactCommand::Show)
            }
            "artifact create" => {
                ArtifactCreateArgs::from_arg_matches(leaf).map(DoltArtifactCommand::Create)
            }
            _ => ArtifactUpdateArgs::from_arg_matches(leaf).map(DoltArtifactCommand::Update),
        }
        .map_err(|error| invalid(safe_parse_message(error.kind())))?;
        if common.project.is_some() {
            return Err(invalid(
                "Use Artifact --scope or --area instead of --project.",
            ));
        }
        let role = role::resolve(&matches).map_err(invalid)?;
        let mut command = Command::DoltArtifact(command);
        command.assign_role(role);
        Ok(Invocation {
            role,
            common,
            command,
            command_name: command_name.clone(),
        })
    })())
}

fn unknown_long_name<'a>(leaf: &clap::Command, invalid: &'a str) -> Option<&'a str> {
    let long = invalid.strip_prefix("--")?.split('=').next()?;
    (long.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && long
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && !leaf.get_arguments().any(|arg| {
            arg.get_long() == Some(long)
                || arg
                    .get_all_aliases()
                    .is_some_and(|aliases| aliases.contains(&long))
        }))
    .then_some(long)
}

fn unknown_short_name(leaf: &clap::Command, invalid: &str) -> Option<char> {
    let mut chars = invalid.strip_prefix('-')?.chars();
    let flag = chars.next()?;
    (chars.next().is_none()
        && !matches!(flag, '-' | '=')
        && !flag.is_whitespace()
        && !flag.is_control()
        && !leaf.get_arguments().any(|arg| {
            arg.get_short() == Some(flag)
                || arg
                    .get_all_short_aliases()
                    .is_some_and(|aliases| aliases.contains(&flag))
        }))
    .then_some(flag)
}

fn recover_context_resolve(
    cli: &clap::Command,
    args: &[OsString],
    partial: &ArgMatches,
    error: &clap::Error,
) -> Option<ArgMatches> {
    let ("context", context) = partial.subcommand()? else {
        return None;
    };
    let ("resolve", _) = context.subcommand()? else {
        return None;
    };
    replay_unknown_options(cli, args, error, ("context", "resolve"), true, false)
}

fn replay_unknown_options(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    (domain, action): (&str, &str),
    require_equals: bool,
    allow_missing: bool,
) -> Option<ArgMatches> {
    let mut retry = cli.clone();
    let mut error = error;
    let mut next_error;
    let mut recovered_ids = Vec::new();
    // Each replay adds one distinct option. Cap reparsing even for very long
    // argument lists and retain the original error and partial matches on failure.
    const MAX_RECOVERED_OPTIONS: usize = 32;
    for _ in 0..MAX_RECOVERED_OPTIONS {
        if error.kind() != ErrorKind::UnknownArgument {
            return None;
        }
        let Some(ContextValue::String(invalid)) = error.get(ContextKind::InvalidArg) else {
            return None;
        };
        let leaf = retry.find_subcommand(domain)?.find_subcommand(action)?;
        let option = if let Some(long) = unknown_long_name(leaf, invalid) {
            Arg::new(format!("recovered_unknown_--{long}")).long(long.to_owned())
        } else {
            let flag = unknown_short_name(leaf, invalid)?;
            Arg::new(format!("recovered_unknown_-{flag}")).short(flag)
        };
        recovered_ids.push(option.get_id().clone());
        // Clap keeps equals values opaque, walks short clusters, and
        // leaves separated values and the option terminator in place.
        let option = option
            .action(ArgAction::Append)
            .num_args(0..=1)
            .require_equals(require_equals)
            .value_parser(OsStringValueParser::new())
            .hide(true);
        retry = retry.mut_subcommand(domain, |command| {
            command.mut_subcommand(action, |leaf| leaf.arg(option))
        });
        let matches = match retry.clone().try_get_matches_from(args) {
            Ok(matches) => matches,
            Err(error) if allow_missing && error.kind() == ErrorKind::MissingRequiredArgument => {
                retry.ignore_errors(true).try_get_matches_from(args).ok()?
            }
            Err(failure) => {
                next_error = failure;
                error = &next_error;
                continue;
            }
        };
        let leaf = matches
            .subcommand_matches(domain)?
            .subcommand_matches(action)?;
        return recovered_ids
            .iter()
            .all(|id| leaf.value_source(id.as_str()) == Some(ValueSource::CommandLine))
            .then_some(matches);
    }
    None
}

fn recover_unknown_long(
    cli: &clap::Command,
    args: &[OsString],
    partial: &ArgMatches,
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let (matched_domain, matched) = partial.subcommand()?;
    if matched_domain != domain {
        return None;
    }
    let (action, _) = matched.subcommand()?;
    if matches!(
        (domain, action),
        (
            "issue",
            "set-parent"
                | "release"
                | "recover"
                | "submit"
                | "cancel"
                | "reopen"
                | "submit-epic"
                | "request-changes"
                | "accept"
        )
    ) {
        return [true, false].into_iter().find_map(|equals| {
            replay_unknown_options(cli, args, error, (domain, action), equals, true)
        });
    }
    let named_write = matches!(
        (domain, action),
        ("area" | "project", "create") | ("bot", "register")
    );
    let positional_write = matches!(
        (domain, action),
        ("project", "add-issue" | "set-slug")
            | (
                "issue",
                "add-dependency"
                    | "remove-dependency"
                    | "select"
                    | "claim"
                    | "release"
                    | "recover"
                    | "submit"
                    | "submit-epic"
                    | "request-changes"
                    | "accept"
                    | "set-parent"
            )
            | ("bot", "retire")
    );
    if !(named_write
        || positional_write
        || matches!(
            (domain, action),
            (
                "workspace",
                "init"
                    | "doctor"
                    | "status"
                    | "start"
                    | "stop"
                    | "recover"
                    | "migrate-project-slugs"
            ) | ("artifact", "create")
                | ("backup", "create" | "restore")
                | ("conversation", "import")
                | (_, "list" | "show")
        ))
    {
        return None;
    }
    let Some(ContextValue::String(invalid)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    let leaf = cli.find_subcommand(domain)?.find_subcommand(action)?;
    const UNKNOWN_OPTION: &str = "recovered_unknown_long";
    let recovered = Arg::new(UNKNOWN_OPTION).long(unknown_long_name(leaf, invalid)?.to_owned());

    let workspace_init = (domain, action) == ("workspace", "init");
    let backup = domain == "backup";
    let allow_incomplete = named_write || positional_write || backup;
    let accept_value = workspace_init
        || named_write
        || backup
        || matches!(
            (domain, action),
            ("label", "list") | ("artifact", "create") | ("conversation", "import")
        );
    // When the command has positional IDs, first let those slots consume
    // ordinary tokens. Try a separated unknown-option value if that fails.
    let modes: &[bool] = if positional_write {
        &[false, true]
    } else {
        &[accept_value]
    };
    let build_retry = |accept_value: bool| {
        cli.clone().mut_subcommand(domain, |command| {
            command.mut_subcommand(action, |leaf| {
                let leaf = if workspace_init {
                    leaf.mut_arg("target", |arg| arg.required(false))
                } else {
                    leaf
                };
                leaf.arg(
                    recovered
                        .clone()
                        .num_args(0..=1)
                        .require_equals(!accept_value)
                        .value_parser(OsStringValueParser::new())
                        .hide(true),
                )
            })
        })
    };
    let end = if workspace_init {
        args.iter()
            .enumerate()
            .skip(1)
            .find(|(_, arg)| *arg == "--")
            .map_or(args.len(), |(index, _)| index)
    } else {
        args.len()
    };
    let recognized = |matches: &ArgMatches| {
        matches
            .subcommand_matches(domain)
            .and_then(|command| command.subcommand_matches(action))
            .is_some_and(|leaf| leaf.value_source(UNKNOWN_OPTION) == Some(ValueSource::CommandLine))
    };
    let mut missing = None;
    for &accept_value in modes {
        let retry = build_retry(accept_value);
        match retry.clone().try_get_matches_from(&args[..end]) {
            Ok(matches) if recognized(&matches) => return Some(matches),
            Err(error)
                if allow_incomplete
                    && missing.is_none()
                    && error.kind() == ErrorKind::MissingRequiredArgument =>
            {
                missing = retry
                    .ignore_errors(true)
                    .try_get_matches_from(&args[..end])
                    .ok()
                    .filter(recognized);
            }
            _ => {}
        }
    }
    missing
}

fn retry_domain_failure(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if !args.iter().skip(1).any(|arg| arg == domain) {
        return None;
    }

    let writes: &[&str] = match domain {
        "issue" => &[
            "note",
            "create",
            "update",
            "select",
            "claim",
            "cancel",
            "reopen",
            "set-parent",
            "release",
            "recover",
            "submit",
            "submit-epic",
            "request-changes",
            "accept",
            "add-dependency",
            "remove-dependency",
        ],
        "bot" => &["register", "retire"],
        _ => &[],
    };
    if !writes.is_empty()
        && let Some(matches) = retry_write_failure(cli, args, error.kind(), domain, writes)
    {
        return Some(matches);
    }

    let recovery = extended_error_options(cli.clone()).mut_subcommand(domain, |command| {
        if domain == "resource" {
            // Options used on the wrong leaf still have known value boundaries.
            let list_options = command
                .find_subcommand("list")
                .expect("resource list is registered")
                .get_arguments()
                .filter(|arg| {
                    matches!(
                        arg.get_id().as_str(),
                        "all" | "area" | "issue" | "limit" | "cursor"
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            return extended_help_probe(command)
                .mut_subcommand("list", extended_error_options)
                .mut_subcommand("show", |show| {
                    extended_error_options(show.args(list_options))
                });
        }
        extended_help_probe(command).mut_subcommands(extended_error_options)
    });
    let matches = recovery
        .clone()
        .try_get_matches_from(args)
        .ok()
        .or_else(|| {
            let partial = recovery
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            recover_unknown_long(&recovery, args, &partial, error, domain).or(Some(partial))
        })?;
    matches.subcommand_matches(domain)?.subcommand()?;
    Some(matches)
}

fn extended_error_options(command: clap::Command) -> clap::Command {
    // Recover only output selection. Keep Clap's token boundaries, including
    // attached literal values and everything after the end-of-options marker.
    extended_help_probe(command)
        .args_override_self(true)
        .mut_args(|arg| {
            let arg = match arg.get_id().as_str() {
                "json" => {
                    // A bare switch has an empty occurrence. Keep attached
                    // values inert and retain all independent occurrences.
                    return arg
                        .action(ArgAction::Append)
                        .overrides_with(clap::builder::Resettable::Reset)
                        .value_parser(OsStringValueParser::new())
                        .num_args(0..=1)
                        .require_equals(true);
                }
                "project" => arg.value_parser(StringValueParser::new()),
                "format" => arg.value_parser(StringValueParser::new().map(|value| {
                    if value == "json" {
                        Format::Json
                    } else {
                        Format::Text
                    }
                })),
                _ => arg,
            };
            if arg.is_positional() || arg.get_id() == "extended_help_probe" {
                arg
            } else if arg.get_action().takes_values() {
                arg.allow_negative_numbers(true).num_args(0..=1)
            } else {
                // Recover from a malformed attached flag value without
                // consuming a subsequent token.
                arg.action(ArgAction::Set)
                    .value_parser(StringValueParser::new())
                    .num_args(0..=1)
                    .require_equals(true)
            }
        })
}

fn extended_help_probe(command: clap::Command) -> clap::Command {
    let command = command.disable_help_flag(true);
    if command
        .get_arguments()
        .any(|arg| arg.get_long() == Some("help"))
    {
        return command;
    }
    command.arg(
        Arg::new("extended_help_probe")
            .short('h')
            .long("help")
            .action(ArgAction::SetTrue),
    )
}

fn retry_issue_query(cli: &clap::Command, args: &[OsString]) -> Option<ArgMatches> {
    // A malformed Project must reach the Project UUID check after Clap has read
    // the output format. Keep the original parser for all other commands.
    let retry = defer_project_check(cli.clone().mut_subcommand("issue", |issue| {
        issue
            .mut_subcommand("list", defer_project_check)
            .mut_subcommand("ready", defer_project_check)
            .mut_subcommand("blocked", defer_project_check)
    }));
    let matches = retry.try_get_matches_from(args).ok()?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (matches!(
        command.as_str(),
        "issue list" | "issue ready" | "issue blocked"
    ))
    .then_some(matches)
}

fn retry_config_show(
    cli: &clap::Command,
    args: &[OsString],
    error_matches: &mut Option<ArgMatches>,
) -> Option<Result<ArgMatches, clap::Error>> {
    // Relax Project parsing to recover output flags and preserve the original error.
    let accept_numeric_project = |command: clap::Command| {
        defer_project_check(command).mut_arg("project", |arg| arg.allow_negative_numbers(true))
    };
    let retry = accept_numeric_project(cli.clone().mut_subcommand("config", |config| {
        config.mut_subcommand("show", accept_numeric_project)
    }));
    let is_config_show = |matches: &ArgMatches| {
        matched_leaf(cli, matches).is_some_and(|(command, _)| command == "config show")
    };
    match retry.clone().try_get_matches_from(args) {
        Ok(matches) => is_config_show(&matches).then_some(Ok(matches)),
        Err(error) => {
            // Recover metadata past duplicate, missing, or empty values.
            // Clap still distinguishes flags from values.
            let relaxed = |arg: Arg| {
                arg.action(ArgAction::Append)
                    .num_args(0..=1)
                    .value_parser(OsStringValueParser::new())
            };
            *error_matches = retry
                .mut_subcommand("config", |config| {
                    config.mut_subcommand("show", |show| {
                        show.mut_args(|arg| match arg.get_id().as_str() {
                            "scope" | "area" | "resource" | "workspace_id" | "database"
                            | "port" => relaxed(arg),
                            _ => arg,
                        })
                    })
                })
                .try_get_matches_from(args)
                .ok()
                .filter(is_config_show);
            error_matches.as_ref().map(|_| Err(error))
        }
    }
}

fn retry_scoped_read_failure(
    cli: &clap::Command,
    args: &[OsString],
    error: &clap::Error,
    domain: &str,
) -> Option<ArgMatches> {
    if !matches!(
        error.kind(),
        ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::UnknownArgument
            | ErrorKind::ArgumentConflict
            | ErrorKind::TooManyValues
    ) {
        return None;
    }
    // Recover the output envelope from Clap's actual option boundaries. The
    // original parse error still applies and these values never reach dispatch.
    let recover_value = |arg: clap::Arg| {
        arg.action(ArgAction::Append)
            .allow_negative_numbers(true)
            .num_args(0..=1)
    };
    let recover_scope = |command| {
        defer_project_check(command).mut_args(|arg| match arg.get_id().as_str() {
            "project" => recover_value(arg),
            "workspace" => recover_value(arg.value_parser(StringValueParser::new())),
            "workspace_scope" if domain == "directive" => {
                recover_value(arg.value_parser(StringValueParser::new())).require_equals(true)
            }
            _ => arg,
        })
    };
    let retry = recover_scope(cli.clone().mut_subcommand(domain, |command| {
        command.mut_subcommands(|leaf| {
            recover_scope(leaf).mut_args(|arg| match arg.get_id().as_str() {
                "database" | "workspace_id" | "port" | "cursor" | "area" | "asset_commit"
                | "include_artifact" | "evidence_file" | "invocation_id" => recover_value(arg),
                "status" | "limit" | "role" | "actor" | "issue" | "bot" | "budget"
                | "policy_root" => recover_value(arg.value_parser(StringValueParser::new())),
                "bot_id" | "id" => arg
                    .value_parser(StringValueParser::new())
                    .allow_negative_numbers(true),
                _ => arg,
            })
        })
    }));
    let matches = retry.clone().try_get_matches_from(args).ok().or_else(|| {
        if domain != "directive" || error.kind() != ErrorKind::UnknownArgument {
            return None;
        }
        let partial = retry
            .clone()
            .ignore_errors(true)
            .try_get_matches_from(args)
            .ok()?;
        // Recovery only needs output metadata, even if show has no ID.
        let retry = retry.mut_subcommand(domain, |command| {
            command.mut_subcommand("show", |show| show.mut_arg("id", |id| id.required(false)))
        });
        recover_unknown_long(&retry, args, &partial, error, domain)
    })?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (command
        .split_once(' ')
        .is_some_and(|(matched, _)| matched == domain))
    .then_some(matches)
}

fn retry_conversation_failure(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
    action: &str,
) -> Option<ArgMatches> {
    if !matches!(
        kind,
        ErrorKind::UnknownArgument
            | ErrorKind::ArgumentConflict
            | ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::InvalidUtf8
            | ErrorKind::TooManyValues
    ) {
        return None;
    }
    const SCOPED_VALUES: &[&str] = &["workspace", "project", "project-root", "at"];
    let leaf_values: &[&str] = match action {
        "list" => &["bot", "limit", "cursor", "workspace-id", "database", "port"],
        "import" => &[
            "bot",
            "file",
            "title",
            "session-ref",
            "workspace-id",
            "database",
            "port",
        ],
        "export" => &[
            "bot",
            "id",
            "workspace-id",
            "database",
            "port",
            "destination",
        ],
        _ => &["bot", "id", "workspace-id", "database", "port"],
    };
    let recover_metadata = |command: clap::Command, leaf: bool| {
        command.mut_args(|arg| {
            let Some(long) = arg.get_long() else {
                return arg;
            };
            if !SCOPED_VALUES.contains(&long)
                && !(leaf && leaf_values.contains(&long))
                && long != "authority"
            {
                return arg;
            }
            let attached_only = long == "authority";
            arg.action(ArgAction::Append)
                .value_parser(OsStringValueParser::new())
                .num_args(0..=1)
                .require_equals(attached_only)
        })
    };
    let retry = recover_metadata(cli.clone(), false)
        .mut_subcommand("conversation", |conversation| {
            conversation.mut_subcommand(action, |leaf| recover_metadata(leaf, true))
        });
    // Join a split single-dash value only after a known value-taking option.
    // Clap still recognizes all long options, equals values and the -- boundary.
    // These matches supply output metadata only. The original error is retained.
    let mut args = args.iter().cloned().peekable();
    let mut normalized = Vec::new();
    normalized.extend(args.next());
    while let Some(mut arg) = args.next() {
        if arg == "--" {
            normalized.push(arg);
            normalized.extend(args);
            break;
        }
        if arg
            .to_str()
            .and_then(|arg| arg.strip_prefix("--"))
            .is_some_and(|name| SCOPED_VALUES.contains(&name) || leaf_values.contains(&name))
            && args.peek().is_some_and(
                |value| matches!(value.as_encoded_bytes(), [b'-', next, ..] if *next != b'-'),
            )
        {
            arg.push("=");
            arg.push(args.next().expect("peeked selector value"));
        }
        normalized.push(arg);
    }
    let matches = retry.try_get_matches_from(normalized).ok()?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (command == format!("conversation {action}")).then_some(matches)
}

// Only recover output flags. Keep the strict parser's error even when a
// malformed decision would normally require or conflict with other options.
fn write_error_options(command: clap::Command) -> clap::Command {
    use clap::builder::Resettable::Reset;
    extended_error_options(command).mut_args(|arg| {
        if (arg.get_long().is_some() || arg.is_positional())
            && !matches!(
                arg.get_id().as_str(),
                "format" | "json" | "extended_help_probe"
            )
        {
            arg.required(false)
                .required_unless_present(Reset)
                .requires(Reset)
                .conflicts_with(Reset)
                .value_parser(OsStringValueParser::new())
        } else {
            arg
        }
    })
}

fn retry_write_failure(
    cli: &clap::Command,
    args: &[OsString],
    kind: ErrorKind,
    domain: &str,
    actions: &[&str],
) -> Option<ArgMatches> {
    if !matches!(
        kind,
        ErrorKind::ValueValidation
            | ErrorKind::InvalidValue
            | ErrorKind::ArgumentConflict
            | ErrorKind::UnknownArgument
            | ErrorKind::TooManyValues
            | ErrorKind::InvalidUtf8
    ) {
        return None;
    }
    let retry = write_error_options(cli.clone().disable_help_subcommand(true)).mut_subcommand(
        domain,
        |command| {
            extended_help_probe(command).mut_subcommands(|leaf| {
                if !actions.contains(&leaf.get_name()) {
                    return leaf;
                }
                write_error_options(leaf).arg(
                    Arg::new("write_error_extra_values")
                        .num_args(0..)
                        .action(ArgAction::Append)
                        .value_parser(OsStringValueParser::new())
                        .hide(true),
                )
            })
        },
    );
    let matches = match retry.clone().try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::UnknownArgument => {
            // A malformed review can also include unknown switches. Use the
            // same bounded replay as transitions on this output-only parser.
            let partial = retry
                .clone()
                .ignore_errors(true)
                .try_get_matches_from(args)
                .ok()?;
            let (matched_domain, action) = review::inline_command(&partial)?;
            if matched_domain != domain || !actions.contains(&action) {
                return None;
            }
            replay_unknown_options(&retry, args, &error, (domain, action), true, false)?
        }
        Err(_) => return None,
    };
    let (command, _) = matched_leaf(cli, &matches)?;
    let (actual_domain, action) = command.split_once(' ')?;
    (actual_domain == domain && actions.contains(&action)).then_some(matches)
}

fn retry_area_read(cli: &clap::Command, args: &[OsString]) -> Option<ArgMatches> {
    // Recover the output options for the original error. A forbidden Project
    // or negative cursor can stop the initial parse before it sees them.
    let retry = defer_project_check(cli.clone().mut_subcommand("area", |area| {
        area.mut_subcommand("list", |list| {
            defer_project_check(list).mut_arg("cursor", |arg| arg.allow_negative_numbers(true))
        })
        .mut_subcommand("tree", defer_project_check)
        .mut_subcommand("show", defer_project_check)
    }));
    let matches = retry.try_get_matches_from(args).ok()?;
    let (command, _) = matched_leaf(cli, &matches)?;
    (matches!(command.as_str(), "area list" | "area tree" | "area show")).then_some(matches)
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
    pub(crate) fn issue_transition_args(&self) -> Option<&IssueTransitionArgs> {
        match self {
            Self::IssueSelect(args) => Some(args),
            Self::IssueClaim(args) => Some(&args.transition),
            Self::IssueCancel(args) | Self::IssueReopen(args) => Some(&args.transition),
            Self::IssueRelease(args, _) => Some(&args.stopped.claim_args.transition),
            Self::IssueSubmit(args) => Some(&args.stopped.claim_args.transition),
            Self::IssueSubmitEpic(args) => Some(&args.transition),
            Self::IssueRequestChanges(args) => Some(&args.transition),
            Self::IssueAccept(args) => Some(&args.review.transition),
            _ => None,
        }
    }

    fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.work_root.is_some()
            && self.issue_transition_args().is_none()
            && !matches!(
                self,
                Self::Config(_)
                    | Self::Workspace(WorkspaceAction::Readiness(_))
                    | Self::Draft(_)
                    | Self::Issue(_)
                    | Self::IssueCreate(_)
                    | Self::IssueUpdate(_)
                    | Self::IssueNote(_)
                    | Self::Area(_)
                    | Self::IssueDependency(_, _)
                    | Self::IssueParent(_)
                    | Self::Resource(_)
                    | Self::Label(_)
                    | Self::Directive(_)
                    | Self::Bot(_)
                    | Self::Conversation(_)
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
            Self::Config(ConfigCommand::Export(_))
                if common.workspace.is_some() || common.project.is_some() =>
            {
                Err("Config export uses the saved selection without overrides.")
            }
            Self::Config(ConfigCommand::Setup(args))
                if (args.workspace_slug.is_some() && common.workspace.is_some())
                    || (args.from_file.is_some()
                        && (common.workspace.is_some() || common.project.is_some())) =>
            {
                Err("Select one workspace or apply a portable selection without overrides.")
            }
            Self::Config(ConfigCommand::Show(args))
                if matches!(args.target.scope, ConfigScope::WorkRoot) =>
            {
                if args.resource.is_some() {
                    return Err("Work-root configuration does not accept --resource.");
                }
                if !args.verify_runtime && args.dolt_target.has_any() && !args.dolt_target.has_all()
                {
                    return Err(
                        "Dolt verification requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Config(ConfigCommand::Show(args))
                if common.work_root.is_some() || args.verify_runtime =>
            {
                Err("Use --work-root and --verify-runtime with config show --scope work-root.")
            }
            Self::Config(ConfigCommand::Show(args)) if args.dolt_target.has_any() => {
                if !matches!(args.target.scope, ConfigScope::Resolved) {
                    return Err("Dolt verification requires config show --scope resolved.");
                }
                if !args.dolt_target.has_all() {
                    return Err(
                        "Dolt verification requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Validate(args) => args.validate_dolt_selection(common),
            Self::Operation(OperationCommand::Show(_)) => {
                if common.project.is_some() {
                    return Err("Operation show requires exact current Area and Issue scope.");
                }
                Ok(())
            }
            Self::Context(ContextCommand::Resolve(args)) => {
                if args.policy_root.is_none() {
                    if common.workspace.is_some()
                        && args.target.has_all()
                        && common.work_root.is_none()
                    {
                        return Err(
                            "Context resolve requires --workspace, --workspace-id, --database, --port, and --policy-root.",
                        );
                    }
                    return Err("Context resolve requires an explicit --policy-root.");
                }
                Ok(())
            }
            Self::Area(command) => command.validate_dolt_selection(common),
            Self::Resource(command) => command.validate_dolt_selection(common),
            Self::Workspace(WorkspaceAction::Readiness(args)) => {
                if common.work_root.is_none()
                    || common.workspace.is_none()
                    || common.project.is_none()
                    || args.target.workspace_id.is_none()
                {
                    return Err(
                        "Readiness requires --work-root, --workspace, --workspace-id and --project.",
                    );
                }
                Ok(())
            }
            Self::Workspace(WorkspaceAction::Runtime(WorkspaceCommand::Status(target))) => {
                if common.project.is_some() {
                    return Err(
                        "Workspace status accepts only workspace, database, and output selection.",
                    );
                }
                if target.has_any() && !target.has_all() {
                    return Err(
                        "Database inspection requires --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Workspace(WorkspaceAction::Doctor { target, endpoint }) => {
                if common.project.is_some() {
                    return Err(
                        "Workspace doctor accepts only target, workspace, database, and output selection.",
                    );
                }
                if target.is_some() == common.workspace.is_some() {
                    return Err(
                        "Workspace doctor requires exactly one of --target or --workspace.",
                    );
                }
                if endpoint.has_any() && (target.is_some() || !endpoint.has_all()) {
                    return Err(
                        "Database inspection requires --workspace, --workspace-id, --database, and --port.",
                    );
                }
                Ok(())
            }
            Self::Backup(BackupCommand::Restore { .. }) => {
                if common.workspace.is_some() || common.project.is_some() {
                    return Err("Backup restore accepts only --source and --target for selection.");
                }
                Ok(())
            }
            Self::Backup(BackupCommand::Create { .. }) => {
                if common.workspace.is_none() || common.project.is_some() {
                    return Err(
                        "Backup create requires an explicit --workspace and does not accept --project.",
                    );
                }
                Ok(())
            }
            Self::Workspace(WorkspaceAction::Runtime(
                WorkspaceCommand::Start { .. }
                | WorkspaceCommand::Stop
                | WorkspaceCommand::Recover { .. }
                | WorkspaceCommand::MigrateProjectSlugs,
            )) => {
                if common.workspace.is_none() || common.project.is_some() {
                    return Err(
                        "Workspace maintenance and runtime commands require an explicit --workspace and do not accept --project.",
                    );
                }
                Ok(())
            }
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
            command if command.issue_transition_args().is_some() => {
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
            Self::IssueNote(args) => {
                if !crate::dolt::issue_note::HOLDER_NOTE_KINDS.contains(&args.kind.as_str()) {
                    return Err("Issue note requires --kind progress, evidence, or handoff.");
                }
                if common.project.is_some() {
                    return Err("Issue note requires exact current Area and Issue scope.");
                }
                Ok(())
            }
            Self::Conversation(command) => {
                let export = matches!(command, ConversationCommand::Export { .. });
                if matches!(
                    command,
                    ConversationCommand::Export {
                        destination: None,
                        ..
                    }
                ) {
                    return Err("Conversation export requires --destination.");
                }
                if common.project.is_some() {
                    return Err(if export {
                        "Conversation export accepts only explicit workspace and conversation selection."
                    } else {
                        "Conversation show accepts only explicit workspace and conversation selection."
                    });
                }
                Ok(())
            }
            Self::Bot(command) => command.validate(common),
            Self::Workspace(WorkspaceAction::Init { .. })
                if common.workspace.is_some() || common.project.is_some() =>
            {
                Err("workspace init accepts only --target and output selection.")
            }
            _ => Ok(()),
        }
    }
}

impl BotCommand {
    fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.project.is_none() {
            return Ok(());
        }
        Err(match self {
            Self::Register(_) => "Bot register applies to the selected workspace.",
            Self::Retire(_) => "Bot retire applies to the selected workspace.",
            Self::Show {
                asset_commit: Some(_),
                ..
            } => "Soul inspection accepts only explicit workspace and Bot selection.",
            _ => "Dolt Bot inspection accepts only an explicit local database and workspace ID.",
        })
    }
}

impl DoltTargetArgs {
    pub(crate) fn has_any(&self) -> bool {
        self.workspace_id.is_some() || self.database.is_some() || self.port.is_some()
    }

    pub(crate) fn has_all(&self) -> bool {
        self.workspace_id.is_some() && self.database.is_some() && self.port.is_some()
    }
}

impl ValidateArgs {
    fn validate_dolt_selection(&self, common: &CommonOptions) -> Result<(), &'static str> {
        const ERROR: &str =
            "Dolt validation accepts only an explicit local database and whole-workspace scope.";
        if common.project.is_some() || (!self.all && common.workspace.is_some()) {
            return Err(ERROR);
        }
        if !self.all {
            return Err("Dolt validation requires --all, --workspace-id, --database, and --port.");
        }
        Ok(())
    }
}

impl AreaCommand {
    fn validate_dolt_selection(&self, common: &CommonOptions) -> Result<(), &'static str> {
        match self {
            Self::Create(_) => {
                if common.project.is_some() {
                    return Err("Area create requires explicit workspace or exact parent scope.");
                }
            }
            _ if common.project.is_some() => {
                return Err(
                    "Dolt Area reads accept only an explicit local database and workspace ID.",
                );
            }
            _ => {}
        }
        Ok(())
    }
}

impl ResourceCommand {
    fn validate_dolt_selection(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.project.is_some() {
            return Err(
                "Dolt Resource reads accept only an explicit local database and workspace ID.",
            );
        }
        Ok(())
    }
}

impl IssueShowArgs {
    fn validate_dolt_selection(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if common.project.is_some() {
            return Err("Dolt issue show accepts only an explicit Issue selector.");
        }
        Ok(())
    }
}
