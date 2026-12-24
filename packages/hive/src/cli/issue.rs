mod transition;

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{ArgMatches, Args, Subcommand};

use super::{
    AgentRole, Cli, Command, CommonOptions, DoltTargetArgs, WriteReview, add_leaf_options,
    decode_args, defer_project_check,
};
#[cfg(target_os = "linux")]
pub(crate) use transition::IssueStopArgs;
pub(crate) use transition::{
    IssueAcceptArgs, IssueReleaseArgs, IssueReviewArgs, IssueSubmitArgs, IssueSubmitEpicArgs,
    IssueTransitionArgs, IssueTransitionCommand,
};
use transition::{IssueClaimArgs, IssueReconcileArgs};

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

impl IssueShowArgs {
    pub(super) fn validate_dolt_selection(
        &self,
        common: &CommonOptions,
    ) -> Result<(), &'static str> {
        if common.project.is_some() {
            return Err("Dolt issue show accepts only an explicit Issue selector.");
        }
        Ok(())
    }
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

impl IssueNoteArgs {
    pub(super) fn validate(&self, common: &CommonOptions) -> Result<(), &'static str> {
        if !crate::dolt::issue::note::HOLDER_NOTE_KINDS.contains(&self.kind.as_str()) {
            return Err("Issue note requires --kind progress, evidence, or handoff.");
        }
        if common.project.is_some() {
            return Err("Issue note requires exact current Area and Issue scope.");
        }
        Ok(())
    }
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

pub(super) const LIST_ACTIONS: &[&str] = &["list", "ready", "blocked"];

#[derive(Clone, Copy)]
pub(crate) enum DependencyAction {
    Add,
    Remove,
}

pub(super) fn add_commands(cli: clap::Command) -> clap::Command {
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

pub(super) fn parse(
    root: &ArgMatches,
    issue: &ArgMatches,
    leaf: &ArgMatches,
) -> Result<Command, &'static str> {
    use Command::IssueTransition;
    use IssueTransitionCommand as Transition;
    Ok(match issue.subcommand_name() {
        Some("note") => Command::IssueNote(decode_args(leaf)?),
        Some("create") => Command::IssueCreate(decode_args(leaf)?),
        Some("update") => Command::IssueUpdate(decode_args(leaf)?),
        Some("select") => IssueTransition(Transition::Select(decode_args(leaf)?)),
        Some("claim") => IssueTransition(Transition::Claim(decode_args(leaf)?)),
        Some("cancel") => IssueTransition(Transition::Cancel(decode_args(leaf)?)),
        Some("reopen") => IssueTransition(Transition::Reopen(decode_args(leaf)?)),
        Some("release") => IssueTransition(Transition::Release(decode_args(leaf)?)),
        Some("recover") => IssueTransition(Transition::Recover(decode_args(leaf)?)),
        Some("submit") => IssueTransition(Transition::Submit(decode_args(leaf)?)),
        Some("submit-epic") => IssueTransition(Transition::SubmitEpic(decode_args(leaf)?)),
        Some("request-changes") => IssueTransition(Transition::RequestChanges(decode_args(leaf)?)),
        Some("accept") => IssueTransition(Transition::Accept(decode_args(leaf)?)),
        Some("set-parent") => Command::IssueParent(decode_args(leaf)?),
        Some("add-dependency") => {
            Command::IssueDependency(decode_args(leaf)?, DependencyAction::Add)
        }
        Some("remove-dependency") => {
            Command::IssueDependency(decode_args(leaf)?, DependencyAction::Remove)
        }
        _ => decode_args::<Cli>(root)?.command,
    })
}

pub(super) fn retry_query(cli: &clap::Command, args: &[OsString]) -> Option<ArgMatches> {
    // A malformed Project must reach the Project UUID check after Clap has read
    // the output format. Keep the original parser for all other commands.
    let retry = defer_project_check(cli.clone().mut_subcommand("issue", |issue| {
        LIST_ACTIONS.iter().fold(issue, |command, &action| {
            command.mut_subcommand(action, defer_project_check)
        })
    }));
    let matches = retry.try_get_matches_from(args).ok()?;
    let action = matches.subcommand_matches("issue")?.subcommand_name()?;
    LIST_ACTIONS.contains(&action).then_some(matches)
}
