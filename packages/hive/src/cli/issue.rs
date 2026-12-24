mod transition;
pub(crate) use transition::IssueTransitionCommand;

use super::{
    Cli, Command, IssueAcceptArgs, IssueClaimArgs, IssueCreateArgs, IssueDependencyArgs,
    IssueNoteArgs, IssueParentArgs, IssueReconcileArgs, IssueReleaseArgs, IssueReviewArgs,
    IssueSubmitArgs, IssueSubmitEpicArgs, IssueTransitionArgs, IssueUpdateArgs, add_leaf_options,
    decode_args,
};
use clap::{ArgMatches, Args};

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
